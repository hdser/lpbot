-- The study of every position emptied on the stored pools (docs/RESEARCH.md, 8 December 2026).
-- Input: the files `lpbot position-outcomes` writes. Run from the repository's folder with
-- any engine that reads Parquet; the figures in the research log came from
--   duckdb < docs/research/position-outcomes.sql
-- Every figure is before gas. "Weighted" is by the dollars deposited.

create or replace view raw as
select * from read_parquet('data/research/position_outcomes/*.parquet');

-- Positions emptied and followed from nothing, with the columns the study groups by.
create or replace table pos as
select *,
  tick_upper - tick_lower as width_ticks,
  -- the range's width as a fraction of its lower price: 0.06 is 6%
  power(1.0001, tick_upper - tick_lower) - 1 as width_frac,
  year(to_timestamp(opened_time)) as yr,
  -- Base and quote: in a dollar pool the dollar is the quote; otherwise token1 is.
  -- Placement is where the range sat at the opening, in the base token's price.
  case
    when opened_tick >= tick_lower and opened_tick < tick_upper then 'around the price'
    when (opened_tick < tick_lower) = (coalesce(dollar_token, 1) = 1) then 'base above the price'
    else 'quote below the price'
  end as placement,
  -- the base token's move in percent, up positive: over the week before the opening, and over the position's life
  (case coalesce(dollar_token, 1) when 1 then 1 else -1 end) * (opened_tick - tick_7d_before) / 100.0 as move_7d,
  (case coalesce(dollar_token, 1) when 1 then 1 else -1 end) * (closed_tick - opened_tick) / 100.0 as move_life,
  case
    when seconds_held = 0 then '0 same block'
    when seconds_held < 3600 then '1 under an hour'
    when seconds_held < 86400 then '2 an hour to a day'
    when seconds_held < 7 * 86400 then '3 a day to a week'
    when seconds_held < 30 * 86400 then '4 a week to a month'
    when seconds_held < 90 * 86400 then '5 one to three months'
    else '6 over three months'
  end as held,
  case
    when power(1.0001, tick_upper - tick_lower) - 1 < 0.005 then '1 under 0.5%'
    when power(1.0001, tick_upper - tick_lower) - 1 < 0.02 then '2 0.5 to 2%'
    when power(1.0001, tick_upper - tick_lower) - 1 < 0.06 then '3 2 to 6%'
    when power(1.0001, tick_upper - tick_lower) - 1 < 0.2 then '4 6 to 20%'
    when power(1.0001, tick_upper - tick_lower) - 1 < 1.0 then '5 20 to 100%'
    else '6 over 100%'
  end as width,
  case
    when in_usd < 1000 then '1 under $1k'
    when in_usd < 10000 then '2 $1k to $10k'
    when in_usd < 100000 then '3 $10k to $100k'
    when in_usd < 1000000 then '4 $100k to $1M'
    else '5 over $1M'
  end as size,
  seconds_in_range * 1.0 / nullif(seconds_held, 0) as in_range,
  -- fees as a share of the deposit, both at the closing price
  case when dollar_token = 0
    then (fees0 + fees1 / closed_price) / nullif(deposited0 + deposited1 / closed_price, 0)
    else (fees0 * closed_price + fees1) / nullif(deposited0 * closed_price + deposited1, 0)
  end as fee_share
from raw
where ended = 'closed' and whole and against_holding is not null and in_usd > 0;

-- Held an hour or more; then the same without the stable pair, split in two halves by the year opened.
create or replace view h as select * from pos where seconds_held >= 3600;
create or replace view v as
select *,
  case when yr <= 2024 then '2023-24' else '2025-26' end as half,
  case
    when move_7d is null then 'unknown'
    when move_7d < -10 then '1 fell over 10%'
    when move_7d < -3 then '2 fell 3 to 10%'
    when move_7d <= 3 then '3 within 3%'
    when move_7d <= 10 then '4 rose 3 to 10%'
    else '5 rose over 10%'
  end as week_before,
  case
    when move_life <= -10 then '1 fell over 10%'
    when move_life <= -3 then '2 fell 3 to 10%'
    when move_life < 3 then '3 within 3%'
    when move_life < 10 then '4 rose 3 to 10%'
    else '5 rose over 10%'
  end as over_its_life
from h where pool_name not like 'USDC/USDT%';

-- The columns every cut shows.
create or replace macro n_ahead(x) as round(100 * avg(case when x > 0 then 1 else 0 end), 1);
create or replace macro weighted(x, w) as round(100 * sum(x * w) / sum(w), 3);

.mode markdown

select '1. Every row, by how it ended' as cut;
select ended, whole, kind, count(*) as positions from raw group by all order by 1, 2 desc, 3;

select '2. Emptied and whole, by the time held (all pools)' as cut;
select held, kind, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn,
  n_ahead(against_holding) as pct_ahead, round(100 * median(against_holding), 4) as median_pct,
  weighted(against_holding, in_usd) as weighted_pct, round(sum(against_holding * in_usd) / 1e6, 1) as against_holding_m
from pos group by all order by 1, 2;

select '3. Volatile pools, held an hour or more: all, and by half' as cut;
select 'all' as half, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  round(100 * median(against_holding), 4) as median_pct, weighted(against_holding, in_usd) as weighted_pct,
  weighted(fee_share, in_usd) as fees_pct, round(sum(against_holding * in_usd) / 1e6, 1) as against_holding_m from v
union all
select half, count(*), round(sum(in_usd) / 1e9, 2), n_ahead(against_holding), round(100 * median(against_holding), 4),
  weighted(against_holding, in_usd), weighted(fee_share, in_usd), round(sum(against_holding * in_usd) / 1e6, 1) from v group by all order by 1;

select '4. By the year opened' as cut;
select yr, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct, weighted(fee_share, in_usd) as fees_pct from v group by all order by 1;

select '5. By pool' as cut;
select pool_name, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct, round(sum(against_holding * in_usd) / 1e6, 1) as against_holding_m
from h group by all having sum(in_usd) > 2e8 order by 3 desc;

select '6. By placement, width, size and the share of the time in range' as cut;
select placement, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct, round(100 * avg(in_range)) as in_range_pct from v group by all order by 2 desc;
select width, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct, round(sum(against_holding * in_usd) / 1e6, 1) as against_holding_m from v group by all order by 1;
select size, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct, round(sum(against_holding * in_usd) / 1e6, 1) as against_holding_m from v group by all order by 1;
select case when in_range < 0.25 then '1 under a quarter' when in_range < 0.75 then '2 a quarter to three' when in_range < 0.999 then '3 most of it' else '4 all of it' end as time_in_range,
  count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct from v group by all order by 1;

select '7. Placement by what the price did over the position''s life' as cut;
select placement, over_its_life, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn,
  n_ahead(against_holding) as pct_ahead, weighted(against_holding, in_usd) as weighted_pct from v group by all order by 1, 2;

select '8. Placement by the base token''s move the week before, in each half' as cut;
select placement, week_before, half, count(*) as positions, round(sum(in_usd) / 1e9, 2) as deposited_bn,
  n_ahead(against_holding) as pct_ahead, weighted(against_holding, in_usd) as weighted_pct
from v where week_before <> 'unknown' group by all order by 1, 2, 3;

select '9. The positions nearest R1: dollars below the price, 3% to 15% wide, on the two 0.3% ETH pools' as cut;
select half, case when move_7d <= -3 then 'after a fall of 3% or more' else 'otherwise' end as week_before,
  count(*) as positions, round(sum(in_usd) / 1e6, 1) as deposited_m, n_ahead(against_holding) as pct_ahead,
  round(100 * median(against_holding), 3) as median_pct, weighted(against_holding, in_usd) as weighted_pct,
  round(median(seconds_held) / 86400.0, 1) as median_days
from v where placement = 'quote below the price' and pool_name in ('USDC/WETH 0.3', 'WETH/USDT 0.3')
  and width_frac between 0.03 and 0.15 group by all order by 1, 2;

select '10. Providers: does a result carry from one half to the next?' as cut;
create or replace table own as
select owner, half, count(*) as n, sum(in_usd) as usd, sum(against_holding * in_usd) as ahead_usd,
  sum(against_holding * in_usd) / sum(in_usd) as w, avg(case when against_holding > 0 then 1.0 else 0 end) as frac
from v group by all;
create or replace macro both_halves(least_n) as table
select a.owner, a.w as w1, b.w as w2, a.frac as f1, b.frac as f2, b.ahead_usd as a2
from own a join own b on a.owner = b.owner
where a.half = '2023-24' and b.half = '2025-26' and a.n >= least_n and b.n >= least_n;
select 20 as positions_in_each_half, count(*) as owners, round(corr(w1, w2), 3) as corr_weighted, round(corr(f1, f2), 3) as corr_share_ahead,
  n_ahead(w1) as pct_ahead_first, n_ahead(w2) as pct_ahead_later,
  round(100 * avg(case when w1 > 0 and w2 > 0 then 1 else 0 end), 1) as pct_ahead_in_both from both_halves(20)
union all
select 5, count(*), round(corr(w1, w2), 3), round(corr(f1, f2), 3), n_ahead(w1), n_ahead(w2),
  round(100 * avg(case when w1 > 0 and w2 > 0 then 1 else 0 end), 1) from both_halves(5);
select least_n as positions_in_each_half, case when w1 > 0 then 'ahead in 2023-24' else 'behind in 2023-24' end as first_half,
  count(*) as owners, n_ahead(w2) as pct_ahead_later, round(100 * median(w2), 3) as median_later_pct, round(sum(a2) / 1e6, 2) as later_m
from (select 20 as least_n, * from both_halves(20) union all select 5, * from both_halves(5)) group by all order by 1 desc, 2;
-- the same owners, their positions split odd and even in time order: what is stable at all
create or replace table split as
select owner, (row_number() over (partition by owner order by opened_block, token_id)) % 2 as odd, in_usd, against_holding from v;
create or replace table so as
select owner, odd, count(*) as n, sum(against_holding * in_usd) / sum(in_usd) as w, avg(case when against_holding > 0 then 1.0 else 0 end) as frac
from split group by all;
select count(*) as owners, round(corr(a.w, b.w), 3) as corr_weighted, round(corr(a.frac, b.frac), 3) as corr_share_ahead
from so a join so b on a.owner = b.owner where a.odd = 1 and b.odd = 0 and a.n >= 20 and b.n >= 20;
select case when n >= 20 then '20 positions or more' else 'fewer' end as owners_with, count(*) as owners, sum(n) as positions,
  round(sum(usd) / 1e9, 2) as deposited_bn, round(sum(ahead) / 1e6, 1) as against_holding_m, n_ahead(ahead) as pct_of_owners_ahead
from (select owner, count(*) as n, sum(in_usd) as usd, sum(against_holding * in_usd) as ahead from v group by owner) group by all order by 1;
select (select round(sum(ahead) / 1e6, 1) from (select sum(against_holding * in_usd) as ahead from v group by owner order by 1 desc limit 20)) as best_20_owners_m,
  (select round(sum(ahead) / 1e6, 1) from (select sum(against_holding * in_usd) as ahead from v group by owner order by 1 asc limit 20)) as worst_20_owners_m;

select '11. Still in a pool at the end of the history, whole, on the volatile pools, by size' as cut;
select case when in_usd < 10000 then '1 under $10k' when in_usd < 1000000 then '2 $10k to $1M' else '3 over $1M' end as deposited,
  count(*) as positions, round(sum(in_usd) / 1e9, 3) as deposited_bn, n_ahead(against_holding) as pct_ahead,
  weighted(against_holding, in_usd) as weighted_pct, round(median(seconds_held) / 86400.0) as median_days
from raw where ended = 'open' and whole and against_holding is not null and in_usd > 0 and pool_name not like 'USDC/USDT%' group by all order by 1;
