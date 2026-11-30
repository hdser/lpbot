// The Safe's Zodiac Roles v2 policy, as code (`docs/PLAN.md`, piece 6;
// `docs/DESIGN.md`, "Custody").
//
// Reads a policy file (see `policy.example.json`) and prints the
// transactions the Safe's owners sign to apply it to the roles modifier:
// every call goes from the Safe to the modifier, as a plain call. Nothing is
// sent and nothing is fetched: the script only builds calldata.
//
//   npm ci --ignore-scripts
//   npm run policy -- --config <policy file>            # the transactions, as JSON
//   npm run policy -- --config <policy file> --builder  # a Safe Transaction Builder batch
//
// Two roles:
//
// - keeper: the position manager's mint (pinned to the listed pools, the NFT
//   to the Safe, each amount within its token's daily mint allowance),
//   decreaseLiquidity, collect (to the Safe) and burn; the router's
//   exactInputSingle (the listed pools only, either way, the output to the
//   Safe, the input within its token's daily swap allowance); approve on the
//   listed tokens to the position manager or the router only. Nothing else:
//   no multicall, no transfer of a token or the NFT, no other target, no
//   ether, no delegate call.
// - watchdog: decreaseLiquidity and collect (to the Safe), so it can end a
//   position and nothing more.
//
// increaseLiquidity is left out on purpose: its parameters name no token, so
// no allowance could meter it, and the planner never sends it.

import { readFileSync } from "node:fs";
import { Interface, getAddress, parseUnits } from "ethers";
import {
  c,
  Clearance,
  encodeKey,
  ExecutionOptions,
  flattenCondition,
  processPermissions,
  rolesAbi,
  type Permission,
  type Target,
} from "zodiac-roles-sdk";

export interface Token {
  address: string;
  decimals: number;
}

export interface PolicyFile {
  chainId: number;
  safe: string;
  roles: string;
  keeper: string;
  watchdog: string;
  positionManager: string;
  router: string;
  tokens: Record<string, Token>;
  pools: { pair: [string, string]; fee: number }[];
  daily: { mint: Record<string, string>; swap: Record<string, string> };
  /** Seconds between refills; a day unless set. */
  period?: number;
}

export interface Transaction {
  to: string;
  value: string;
  data: string;
  operation: 0;
  description: string;
}

export interface Policy {
  chainId: number;
  safe: string;
  roles: string;
  roleKeys: { keeper: string; watchdog: string };
  allowances: { label: string; key: string; daily: string; period: number }[];
  transactions: Transaction[];
}

export const KEEPER_ROLE = "lpbot-keeper";
export const WATCHDOG_ROLE = "lpbot-watchdog";
const DAY = 86_400;

const MINT =
  "mint((address,address,uint24,int24,int24,uint256,uint256,uint256,uint256,address,uint256))";
const MINT_PARAMS =
  "(address token0,address token1,uint24 fee,int24 tickLower,int24 tickUpper,uint256 amount0Desired,uint256 amount1Desired,uint256 amount0Min,uint256 amount1Min,address recipient,uint256 deadline)";
const DECREASE = "decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))";
const COLLECT = "collect((uint256,address,uint128,uint128))";
const COLLECT_PARAMS =
  "(uint256 tokenId,address recipient,uint128 amount0Max,uint128 amount1Max)";
const BURN = "burn(uint256)";
const SWAP =
  "exactInputSingle((address,address,uint24,address,uint256,uint256,uint256,uint160))";
const SWAP_PARAMS =
  "(address tokenIn,address tokenOut,uint24 fee,address recipient,uint256 deadline,uint256 amountIn,uint256 amountOutMinimum,uint160 sqrtPriceLimitX96)";
const APPROVE = "approve(address,uint256)";

/** Why a policy file is refused, with what to do. */
export class PolicyError extends Error {}

function address(value: unknown, what: string): `0x${string}` {
  if (typeof value !== "string" || !/^0x[0-9a-fA-F]{40}$/.test(value)) {
    throw new PolicyError(
      `${what} is ${JSON.stringify(value)}, not an address: set it in the policy file (the ` +
        `committed example keeps "0x..." placeholders; the real file stays on the owner's machine)`,
    );
  }
  return getAddress(value) as `0x${string}`;
}

function allowanceLabel(kind: "mint" | "swap", symbol: string): string {
  return `lpbot-${kind}-${symbol}`;
}

/** The keeper's and the watchdog's permissions. */
export function permissions(file: PolicyFile): {
  keeper: Permission[];
  watchdog: Permission[];
  allowances: Policy["allowances"];
} {
  const manager = address(file.positionManager, "positionManager");
  const router = address(file.router, "router");
  const symbols = Object.keys(file.tokens);
  if (symbols.length === 0) throw new PolicyError("tokens is empty: list WETH, WBTC, USDC, USDT");
  const tokens = new Map<string, Token>();
  for (const symbol of symbols) {
    const t = file.tokens[symbol];
    if (!Number.isInteger(t?.decimals) || t.decimals < 0 || t.decimals > 36) {
      throw new PolicyError(`tokens.${symbol}.decimals must be the token's decimals`);
    }
    tokens.set(symbol, { address: address(t.address, `tokens.${symbol}.address`), decimals: t.decimals });
  }
  const period = file.period ?? DAY;
  if (!Number.isInteger(period) || period <= 0) {
    throw new PolicyError("period must be a whole number of seconds, a day (86400) unless set");
  }
  if (!Array.isArray(file.pools) || file.pools.length === 0) {
    throw new PolicyError("pools is empty: list the pools the bot may mint and swap in");
  }

  const allowances: Policy["allowances"] = [];
  const allowanceOf = (kind: "mint" | "swap", symbol: string): string => {
    const label = allowanceLabel(kind, symbol);
    if (!allowances.some((a) => a.label === label)) {
      const daily = file.daily?.[kind]?.[symbol];
      if (typeof daily !== "string" || daily.trim() === "") {
        throw new PolicyError(
          `daily.${kind}.${symbol} is not set: the most of ${symbol} the keeper may ${kind} in a ` +
            `day, in whole tokens as a string (for example "10.5"), sized to the run's capital`,
        );
      }
      const units = parseUnits(daily, tokens.get(symbol)!.decimals);
      if (units <= 0n) throw new PolicyError(`daily.${kind}.${symbol} must be more than 0`);
      allowances.push({ label, key: encodeKey(label), daily: units.toString(), period });
    }
    return label;
  };

  // One branch a pool for mint, two (one each way) for the swap.
  const mintBranches = [];
  const swapBranches = [];
  const seen = new Set<string>();
  for (const pool of file.pools) {
    const [a, b] = pool.pair ?? [];
    for (const symbol of [a, b]) {
      if (!tokens.has(symbol)) {
        throw new PolicyError(`pool ${a}/${b} names ${symbol}, which is not under tokens`);
      }
    }
    if (a === b) throw new PolicyError(`pool ${a}/${b} pairs a token with itself`);
    if (![100, 500, 3000, 10000].includes(pool.fee)) {
      throw new PolicyError(`pool ${a}/${b} has fee ${pool.fee}; Uniswap v3 tiers are 100, 500, 3000, 10000`);
    }
    // Uniswap orders a pool's tokens by address.
    const [s0, s1] =
      BigInt(tokens.get(a)!.address) < BigInt(tokens.get(b)!.address) ? [a, b] : [b, a];
    const id = `${s0}/${s1}/${pool.fee}`;
    if (seen.has(id)) throw new PolicyError(`pool ${id} is listed twice`);
    seen.add(id);
    const [t0, t1] = [tokens.get(s0)!.address, tokens.get(s1)!.address];
    mintBranches.push({
      token0: t0,
      token1: t1,
      fee: pool.fee,
      amount0Desired: c.withinAllowance(allowanceOf("mint", s0)),
      amount1Desired: c.withinAllowance(allowanceOf("mint", s1)),
      recipient: c.avatar,
    });
    for (const [inSym, outSym] of [
      [s0, s1],
      [s1, s0],
    ]) {
      swapBranches.push({
        tokenIn: tokens.get(inSym)!.address,
        tokenOut: tokens.get(outSym)!.address,
        fee: pool.fee,
        recipient: c.avatar,
        amountIn: c.withinAllowance(allowanceOf("swap", inSym)),
      });
    }
  }
  const oneOrMore = <T,>(branches: T[]) =>
    branches.length === 1 ? branches[0] : (c.or as any)(...branches);

  const keeper: Permission[] = [
    {
      targetAddress: manager,
      signature: MINT,
      condition: c.calldataMatches([oneOrMore(mintBranches)], [MINT_PARAMS]),
    },
    { targetAddress: manager, signature: DECREASE },
    {
      targetAddress: manager,
      signature: COLLECT,
      condition: c.calldataMatches([{ recipient: c.avatar }], [COLLECT_PARAMS]),
    },
    { targetAddress: manager, signature: BURN },
    {
      targetAddress: router,
      signature: SWAP,
      condition: c.calldataMatches([oneOrMore(swapBranches)], [SWAP_PARAMS]),
    },
    ...[...tokens.values()].map((t) => ({
      targetAddress: t.address as `0x${string}`,
      signature: APPROVE,
      condition: c.calldataMatches([c.or(manager, router)], ["address", "uint256"]),
    })),
  ];
  const watchdog: Permission[] = [
    { targetAddress: manager, signature: DECREASE },
    {
      targetAddress: manager,
      signature: COLLECT,
      condition: c.calldataMatches([{ recipient: c.avatar }], [COLLECT_PARAMS]),
    },
  ];
  return { keeper, watchdog, allowances };
}

const roles = new Interface(rolesAbi as any);

function encode(name: string, args: unknown[]): string {
  return roles.encodeFunctionData(name, args);
}

/** The calls that give `roleKey` exactly `targets`. */
function roleCalls(roleKey: string, label: string, targets: Target[]): { data: string; description: string }[] {
  const calls: { data: string; description: string }[] = [];
  for (const target of targets) {
    if (target.clearance !== Clearance.Function) {
      throw new PolicyError(
        `the ${label} would be allowed every function of ${target.address}; the policy scopes ` +
          `functions only`,
      );
    }
    if (target.executionOptions !== ExecutionOptions.None) {
      throw new PolicyError(`the ${label} would be allowed ether or delegate calls to ${target.address}`);
    }
    calls.push({
      data: encode("scopeTarget", [roleKey, target.address]),
      description: `${label}: scope ${target.address}`,
    });
    for (const fn of target.functions) {
      if (fn.executionOptions !== ExecutionOptions.None) {
        throw new PolicyError(
          `the ${label} would be allowed ether or delegate calls on ${target.address} ${fn.selector}`,
        );
      }
      if (fn.wildcarded) {
        calls.push({
          data: encode("allowFunction", [roleKey, target.address, fn.selector, ExecutionOptions.None]),
          description: `${label}: allow ${target.address} ${fn.selector}`,
        });
      } else {
        const flat = flattenCondition(fn.condition!).map((f) => ({
          parent: f.parent,
          paramType: f.paramType,
          operator: f.operator,
          compValue: f.compValue ?? "0x",
        }));
        calls.push({
          data: encode("scopeFunction", [roleKey, target.address, fn.selector, flat, ExecutionOptions.None]),
          description: `${label}: scope ${target.address} ${fn.selector} with ${flat.length} condition(s)`,
        });
      }
    }
  }
  return calls;
}

/** The policy file to the transactions that apply it. */
export function build(file: PolicyFile): Policy {
  if (!Number.isInteger(file.chainId) || file.chainId <= 0) {
    throw new PolicyError("chainId must be set: 1 for mainnet, 31337 for a local fork");
  }
  const safe = address(file.safe, "safe");
  const modifier = address(file.roles, "roles");
  const keeper = address(file.keeper, "keeper");
  const watchdog = address(file.watchdog, "watchdog");
  if (new Set([safe, modifier, keeper, watchdog]).size !== 4) {
    throw new PolicyError("safe, roles, keeper and watchdog must be four different addresses");
  }
  const sets = permissions(file);
  const keeperKey = encodeKey(KEEPER_ROLE);
  const watchdogKey = encodeKey(WATCHDOG_ROLE);
  const calls: { data: string; description: string }[] = [];
  // Allowances first, the members last: nobody can act on a half-applied
  // policy.
  for (const a of sets.allowances) {
    calls.push({
      data: encode("setAllowance", [a.key, a.daily, a.daily, a.daily, a.period, 0]),
      description: `allowance ${a.label}: ${a.daily} a ${a.period} s, refilled to that`,
    });
  }
  calls.push(...roleCalls(keeperKey, "keeper", processPermissions(sets.keeper).targets));
  calls.push(...roleCalls(watchdogKey, "watchdog", processPermissions(sets.watchdog).targets));
  calls.push({
    data: encode("assignRoles", [keeper, [keeperKey], [true]]),
    description: `keeper ${keeper}: member of ${KEEPER_ROLE}`,
  });
  calls.push({
    data: encode("assignRoles", [watchdog, [watchdogKey], [true]]),
    description: `watchdog ${watchdog}: member of ${WATCHDOG_ROLE}`,
  });
  return {
    chainId: file.chainId,
    safe,
    roles: modifier,
    roleKeys: { keeper: keeperKey, watchdog: watchdogKey },
    allowances: sets.allowances,
    transactions: calls.map((call) => ({
      to: modifier,
      value: "0",
      data: call.data,
      operation: 0,
      description: call.description,
    })),
  };
}

/** The batch file the Safe's Transaction Builder app imports. */
export function builderBatch(policy: Policy): unknown {
  return {
    version: "1.0",
    chainId: String(policy.chainId),
    createdAt: 0,
    meta: {
      name: "lpbot roles policy",
      description: "Scopes the keeper and watchdog roles on the Safe's roles modifier",
      txBuilderVersion: "1.18.0",
      createdFromSafeAddress: policy.safe,
    },
    transactions: policy.transactions.map((t) => ({
      to: t.to,
      value: t.value,
      data: t.data,
      contractMethod: null,
      contractInputsValues: null,
    })),
  };
}

function main(argv: string[]): void {
  const at = argv.indexOf("--config");
  if (at < 0 || !argv[at + 1]) {
    throw new PolicyError(
      "usage: npm run policy -- --config <policy file> [--builder]; copy policy.example.json and " +
        "fill in the addresses and the daily allowances",
    );
  }
  const file = JSON.parse(readFileSync(argv[at + 1], "utf8")) as PolicyFile;
  const policy = build(file);
  const out = argv.includes("--builder") ? builderBatch(policy) : policy;
  process.stdout.write(JSON.stringify(out, null, 2) + "\n");
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    if (e instanceof PolicyError) {
      process.stderr.write(`error: ${e.message}\n`);
      process.exit(2);
    }
    throw e;
  }
}
