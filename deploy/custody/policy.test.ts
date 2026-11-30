// What the policy script builds, checked without a chain. The fork test
// (`crates/exec/tests/safe_fork.rs`) applies it to a Safe and attacks it.
//
//   npm test

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Interface, id } from "ethers";
import { rolesAbi } from "zodiac-roles-sdk";
import { build, builderBatch, PolicyError, type PolicyFile } from "./policy.ts";

const roles = new Interface(rolesAbi as any);
const selector = (signature: string) => id(signature).slice(0, 10);

const MANAGER = "0xC36442b4a4522E871399CD717aBDD847Ab11FE88";
const ROUTER = "0xE592427A0AEce92De3Edee1F18E0157C05861564";

function file(): PolicyFile {
  const example = JSON.parse(readFileSync(new URL("./policy.example.json", import.meta.url), "utf8"));
  return {
    ...example,
    chainId: 31337,
    safe: "0x1111111111111111111111111111111111111111",
    roles: "0x2222222222222222222222222222222222222222",
    keeper: "0x3333333333333333333333333333333333333333",
    watchdog: "0x4444444444444444444444444444444444444444",
    daily: {
      mint: { USDC: "1000", WETH: "1", USDT: "1000" },
      swap: { USDC: "1000", WETH: "1", USDT: "1000" },
    },
  };
}

function decoded(policy = build(file())) {
  return policy.transactions.map((t) => ({ t, call: roles.parseTransaction({ data: t.data })! }));
}

test("every transaction is a plain call from the Safe to the roles modifier", () => {
  const policy = build(file());
  assert.ok(policy.transactions.length > 10);
  for (const t of policy.transactions) {
    assert.equal(t.to, policy.roles);
    assert.equal(t.value, "0");
    assert.equal(t.operation, 0);
  }
});

test("no role is cleared for a whole target, ether or a delegate call", () => {
  for (const { call } of decoded()) {
    assert.notEqual(call.name, "allowTarget");
    if (call.name === "scopeFunction") assert.equal(call.args[4], 0n);
    if (call.name === "allowFunction") assert.equal(call.args[3], 0n);
  }
});

test("the keeper gets the position manager's five calls less increase, the swap and approvals; the watchdog two", () => {
  const policy = build(file());
  const by = (role: string) =>
    decoded(policy)
      .filter(({ call }) => ["scopeFunction", "allowFunction"].includes(call.name) && call.args[0] === role)
      .map(({ call }) => `${(call.args[1] as string).toLowerCase()} ${call.args[2]}`)
      .sort();
  const manager = MANAGER.toLowerCase();
  const keeper = by(policy.roleKeys.keeper);
  const tokens = Object.values(file().tokens).map((t) => t.address.toLowerCase());
  const expected = [
    `${manager} ${selector("mint((address,address,uint24,int24,int24,uint256,uint256,uint256,uint256,address,uint256))")}`,
    `${manager} ${selector("decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))")}`,
    `${manager} ${selector("collect((uint256,address,uint128,uint128))")}`,
    `${manager} ${selector("burn(uint256)")}`,
    `${ROUTER.toLowerCase()} ${selector("exactInputSingle((address,address,uint24,address,uint256,uint256,uint256,uint160))")}`,
    ...tokens.map((t) => `${t} ${selector("approve(address,uint256)")}`),
  ].sort();
  assert.deepEqual(keeper, expected);
  for (const refused of [
    "increaseLiquidity((uint256,uint256,uint256,uint256,uint256,uint256))",
    "multicall(bytes[])",
    "transfer(address,uint256)",
    "transferFrom(address,address,uint256)",
    "safeTransferFrom(address,address,uint256)",
  ]) {
    assert.ok(!keeper.some((k) => k.endsWith(selector(refused))), refused);
  }
  assert.deepEqual(by(policy.roleKeys.watchdog), [
    `${manager} ${selector("decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))")}`,
    `${manager} ${selector("collect((uint256,address,uint128,uint128))")}`,
  ].sort());
});

test("allowances come first and the members last, each a day's refill", () => {
  const calls = decoded().map(({ call }) => call);
  const names = calls.map((c) => c.name);
  const lastAllowance = names.lastIndexOf("setAllowance");
  const firstScope = names.indexOf("scopeTarget");
  assert.ok(lastAllowance < firstScope);
  assert.deepEqual(names.slice(-2), ["assignRoles", "assignRoles"]);
  for (const c of calls.filter((c) => c.name === "setAllowance")) {
    const [, balance, maxRefill, refill, period, timestamp] = c.args;
    assert.equal(balance, maxRefill);
    assert.equal(refill, maxRefill);
    assert.equal(period, 86400n);
    assert.equal(timestamp, 0n);
  }
  // One mint and one swap allowance a listed token, in its own units.
  assert.equal(calls.filter((c) => c.name === "setAllowance").length, 6);
  const weth = build(file()).allowances.find((a) => a.label === "lpbot-mint-WETH")!;
  assert.equal(weth.daily, "1000000000000000000");
});

test("placeholders, unknown tokens, missing allowances and repeated pools are refused", () => {
  const bad = (change: (f: PolicyFile) => void, message: RegExp) => {
    const f = file();
    change(f);
    assert.throws(() => build(f), (e: unknown) => e instanceof PolicyError && message.test(e.message));
  };
  bad((f) => (f.safe = "0x..."), /safe is "0x\.\.\."/);
  bad((f) => f.pools.push({ pair: ["WETH", "DAI"], fee: 500 }), /DAI, which is not under tokens/);
  bad((f) => delete (f.daily.swap as any).USDT, /daily\.swap\.USDT is not set/);
  bad((f) => f.pools.push({ pair: ["WETH", "USDC"], fee: 500 }), /listed twice/);
  bad((f) => (f.pools[0].fee = 250), /tiers are/);
  bad((f) => (f.keeper = f.watchdog), /four different addresses/);
  // The committed example itself is refused until filled in.
  const example = JSON.parse(readFileSync(new URL("./policy.example.json", import.meta.url), "utf8"));
  assert.throws(() => build(example), PolicyError);
});

test("the Transaction Builder batch carries the same calls", () => {
  const policy = build(file());
  const batch = builderBatch(policy) as any;
  assert.equal(batch.chainId, "31337");
  assert.deepEqual(
    batch.transactions.map((t: any) => t.data),
    policy.transactions.map((t) => t.data),
  );
});
