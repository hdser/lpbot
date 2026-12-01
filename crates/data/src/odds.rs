//! How often price has made a move of a given size within a given time.
//!
//! The patience decision asks: price is this many ticks away from where it
//! has to get to; how often, in this pool's own recent history, did it
//! cover that distance within the horizon? And when it did not, where was
//! it at the end? Both are counted here, from every starting point in the
//! lookback, on a price path thinned into fixed time steps.
//!
//! [`TickBuckets::move_odds`] is the plain frequency over the lookback.
//! [`TickBuckets::move_odds_given`] counts only the starting points that
//! were in the same state as now: price had moved about as far away, in
//! volatility units, over the same time it has now been away, and, if
//! asked, had stayed away all that time. With too few such starting points
//! it falls back to the plain count.

use lpbot_core::Tick;

/// Changes from one bucket to the next the entry signals' volatility needs
/// ([`TickBuckets::daily_vol_ticks`]).
pub const MIN_VOL_CHANGES: usize = 6;

/// The price path in fixed steps: last, highest and lowest tick of each.
#[derive(Debug, Clone, PartialEq)]
pub struct TickBuckets {
    step: u64,
    /// Start time of the first bucket.
    start: Option<u64>,
    close: Vec<Tick>,
    high: Vec<Tick>,
    low: Vec<Tick>,
}

/// What history says about a move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveOdds {
    /// Share of starting points from which the move was made in time.
    pub p_hit: f64,
    /// Average tick change over the horizon from the starting points that
    /// did not make it. Zero when all of them did.
    pub drift_if_missed: f64,
    /// Starting points counted.
    pub samples: usize,
}

/// The state a starting point must share with now to be counted by
/// [`TickBuckets::move_odds_given`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Given {
    /// How long price has been away, in seconds: each starting point's own
    /// move over that long before it is compared with the move over that
    /// long before now.
    pub away: u64,
    /// Also match on whether price stayed on the far side of where it was
    /// `away` seconds before at every step since: it has been away the
    /// whole time, as a stranded position has.
    pub stayed_away: bool,
    /// Matching starting points needed; with fewer the plain count is used.
    pub min_samples: usize,
}

/// Odds counted by [`TickBuckets::move_odds_given`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GivenOdds {
    pub odds: MoveOdds,
    /// Whether they were counted on the matching starting points only;
    /// `false` when there were too few and the plain count was used.
    pub conditioned: bool,
}

/// Bins of a move away, in units of the volatility over the same time:
/// none or back towards (0), up to half (1), up to one (2), up to two (3),
/// more (4).
fn away_bin(moved: f64, scale: f64) -> u8 {
    let units = moved / scale;
    if units <= 0.0 {
        0
    } else if units <= 0.5 {
        1
    } else if units <= 1.0 {
        2
    } else if units <= 2.0 {
        3
    } else {
        4
    }
}

impl TickBuckets {
    /// `step` is the bucket length in seconds.
    pub fn new(step: u64) -> Self {
        Self {
            step: step.max(1),
            start: None,
            close: Vec::new(),
            high: Vec::new(),
            low: Vec::new(),
        }
    }

    pub fn step(&self) -> u64 {
        self.step
    }

    pub fn len(&self) -> usize {
        self.close.len()
    }

    pub fn is_empty(&self) -> bool {
        self.close.is_empty()
    }

    /// Adds a price observation. Times must not go backwards.
    pub fn push(&mut self, time: u64, tick: Tick) {
        let start = *self.start.get_or_insert(time - time % self.step);
        let index = (time.saturating_sub(start) / self.step) as usize;
        // Quiet buckets carry the last price forward.
        while self.close.len() <= index {
            let last = self.close.last().copied().unwrap_or(tick);
            self.close.push(last);
            self.high.push(last);
            self.low.push(last);
        }
        let i = self.close.len() - 1;
        self.close[i] = tick;
        self.high[i] = self.high[i].max(tick);
        self.low[i] = self.low[i].min(tick);
    }

    /// Realized volatility over the `window` seconds before `now`, scaled
    /// to a day, in ticks: the standard deviation of the closing tick's
    /// change from one bucket to the next, times the square root of the
    /// buckets in a day. A tick is about 0.01% of the price. Only buckets
    /// that ended before `now` count. `None` with fewer than six changes
    /// to measure.
    pub fn daily_vol_ticks(&self, now: u64, window: u64) -> Option<f64> {
        self.realized_vol_ticks(now, window, MIN_VOL_CHANGES)
    }

    /// [`daily_vol_ticks`](Self::daily_vol_ticks) measured on as few as
    /// `min_changes` changes from one bucket to the next (at least two, the
    /// fewest a standard deviation can be taken of). The entry signals ask
    /// for six; a diagnostic over a short stretch, such as a campaign's
    /// life, may ask for fewer. `None` with fewer.
    pub fn realized_vol_ticks(&self, now: u64, window: u64, min_changes: usize) -> Option<f64> {
        let start = self.start?;
        let end = (now.checked_sub(start)? / self.step) as usize;
        let end = end.min(self.close.len());
        let wanted = (window / self.step) as usize + 1;
        let closes = &self.close[end.saturating_sub(wanted)..end];
        if closes.len() < min_changes.max(2) + 1 {
            return None;
        }
        let changes: Vec<f64> = closes.windows(2).map(|w| f64::from(w[1] - w[0])).collect();
        let n = changes.len() as f64;
        let mean = changes.iter().sum::<f64>() / n;
        let variance = changes.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / (n - 1.0);
        Some(variance.sqrt() * (86_400.0 / self.step as f64).sqrt())
    }

    /// How far the price moved over the `window` seconds before `now`, in
    /// ticks: the close of the last bucket that ended by `now` less the
    /// close `window` earlier. `None` without that much history.
    pub fn move_ticks(&self, now: u64, window: u64) -> Option<Tick> {
        let start = self.start?;
        let end = ((now.checked_sub(start)? / self.step) as usize).min(self.close.len());
        let back = (window / self.step) as usize;
        if end < back + 1 {
            return None;
        }
        Some(self.close[end - 1] - self.close[end - 1 - back])
    }

    /// The buckets that ended by `now` and cover the `window` seconds
    /// before it, as indexes into the buckets: the first, and one past the
    /// last. `None` without that much history.
    fn window_buckets(&self, now: u64, window: u64) -> Option<(usize, usize)> {
        let start = self.start?;
        let end = ((now.checked_sub(start)? / self.step) as usize).min(self.close.len());
        let back = (window / self.step) as usize;
        (back > 0 && end > back).then(|| (end - back, end))
    }

    /// The band the price held over the `window` seconds before `now`: its
    /// lowest and highest tick, and the close of the last bucket that
    /// ended by `now`. `None` without that much history.
    pub fn band_ticks(&self, now: u64, window: u64) -> Option<(Tick, Tick, Tick)> {
        let (first, end) = self.window_buckets(now, window)?;
        let low = self.low[first..end].iter().copied().min()?;
        let high = self.high[first..end].iter().copied().max()?;
        Some((low, high, self.close[end - 1]))
    }

    /// How straight the price went over the `window` seconds before `now`:
    /// the window is cut into `steps` equal steps, and the move from its
    /// first close to its last is divided by the sum of the steps' moves,
    /// each counted as positive. 1 is a price that only went one way; a
    /// price that came back to where it started is 0; a random walk gives
    /// about one over the square root of `steps`. A price that did not
    /// move at all is 0. `None` without that much history, or with a step
    /// shorter than a bucket.
    pub fn efficiency(&self, now: u64, window: u64, steps: usize) -> Option<f64> {
        let (first, end) = self.window_buckets(now, window)?;
        // The close before the window opens is where its first step starts.
        let buckets = end - first;
        if steps == 0 || buckets < steps {
            return None;
        }
        let close_at = |step: usize| self.close[first - 1 + buckets * step / steps];
        let mut path = 0i64;
        for step in 1..=steps {
            path += i64::from((close_at(step) - close_at(step - 1)).abs());
        }
        if path == 0 {
            return Some(0.0);
        }
        let net = i64::from((close_at(steps) - close_at(0)).abs());
        Some(net as f64 / path as f64)
    }

    /// Odds of a move of `delta` ticks (up when positive, down when
    /// negative) within `horizon` seconds, over starting points in the
    /// `lookback` seconds before `now`. `None` when the history holds no
    /// starting point with a full horizon after it.
    pub fn move_odds(
        &self,
        now: u64,
        lookback: u64,
        delta: Tick,
        horizon: u64,
    ) -> Option<MoveOdds> {
        let ahead = (horizon / self.step).max(1) as usize;
        let (first, complete) = self.starts(now, lookback, ahead)?;
        Some(self.count(first..complete - ahead, delta, ahead, |_| true))
    }

    /// The starting points [`move_odds`](Self::move_odds) counts: from
    /// `first` to the buckets ended by `now` (`complete`), less a horizon of
    /// `ahead` buckets. The bucket `now` falls in is still filling; it is
    /// left out. `None` when no starting point has a full horizon after it.
    fn starts(&self, now: u64, lookback: u64, ahead: usize) -> Option<(usize, usize)> {
        let start = self.start?;
        let complete = ((now.saturating_sub(start)) / self.step) as usize;
        let complete = complete.min(self.close.len());
        let first = (now.saturating_sub(lookback).saturating_sub(start) / self.step) as usize;
        if complete <= ahead || first + ahead >= complete {
            return None;
        }
        Some((first, complete))
    }

    /// Counts the starting points in `starts` that `counted` keeps: which
    /// made the move of `delta` ticks within `ahead` buckets, and where the
    /// rest ended.
    fn count(
        &self,
        starts: std::ops::Range<usize>,
        delta: Tick,
        ahead: usize,
        counted: impl Fn(usize) -> bool,
    ) -> MoveOdds {
        let (mut hits, mut misses, mut drift) = (0usize, 0usize, 0f64);
        for i in starts {
            if !counted(i) {
                continue;
            }
            let from = self.close[i];
            let window = i + 1..=i + ahead;
            let hit = if delta >= 0 {
                self.high[window].iter().any(|high| high - from >= delta)
            } else {
                self.low[window].iter().any(|low| low - from <= delta)
            };
            if hit {
                hits += 1;
            } else {
                misses += 1;
                drift += f64::from(self.close[i + ahead] - from);
            }
        }
        let samples = hits + misses;
        MoveOdds {
            p_hit: if samples > 0 {
                hits as f64 / samples as f64
            } else {
                0.0
            },
            drift_if_missed: if misses > 0 {
                drift / misses as f64
            } else {
                0.0
            },
            samples,
        }
    }

    /// Odds of a move of `delta` ticks within `horizon` seconds, as
    /// [`move_odds`](Self::move_odds) counts them, but over the starting
    /// points in the same state as now (see [`Given`]). Price must move
    /// `delta` to come back, so it went away the other way: a starting
    /// point matches when its own move over `given.away` seconds before it,
    /// in that direction and in units of the lookback's volatility over that
    /// time, falls in the same bin as the move before now (none or back,
    /// up to half, up to one, up to two, more). With `stayed_away` it must
    /// also match on whether price stayed beyond where it was that long
    /// before, at every step since. With fewer than `given.min_samples`
    /// matching starting points, or no volatility to measure the move in,
    /// the plain count; `None` exactly when that is `None`.
    pub fn move_odds_given(
        &self,
        now: u64,
        lookback: u64,
        delta: Tick,
        horizon: u64,
        given: &Given,
    ) -> Option<GivenOdds> {
        let plain = GivenOdds {
            odds: self.move_odds(now, lookback, delta, horizon)?,
            conditioned: false,
        };
        let ahead = (horizon / self.step).max(1) as usize;
        let (first, complete) = self.starts(now, lookback, ahead)?;
        let back = ((given.away / self.step) as usize).max(1);
        let current = complete - 1;
        if delta == 0 || current < back {
            return Some(plain);
        }
        // The step-to-step volatility over the lookback, scaled to `back`
        // steps: what a move away of that long is measured in.
        let changes: Vec<f64> = (first.max(1)..complete)
            .map(|j| f64::from(self.close[j] - self.close[j - 1]))
            .collect();
        if changes.len() < 2 {
            return Some(plain);
        }
        let n = changes.len() as f64;
        let mean = changes.iter().sum::<f64>() / n;
        let variance = changes.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / (n - 1.0);
        let scale = variance.sqrt() * (back as f64).sqrt();
        if !scale.is_finite() || scale <= 0.0 {
            return Some(plain);
        }
        // Away is the other way from the move that brings price back.
        let away: Tick = if delta > 0 { -1 } else { 1 };
        let moved = |i: usize| f64::from(away * (self.close[i] - self.close[i - back]));
        let stayed = |i: usize| {
            let from = self.close[i - back];
            self.close[i + 1 - back..=i]
                .iter()
                .all(|close| away * (close - from) > 0)
        };
        let bin = away_bin(moved(current), scale);
        let stayed_now = stayed(current);
        let odds = self.count(first.max(back)..complete - ahead, delta, ahead, |i| {
            away_bin(moved(i), scale) == bin && (!given.stayed_away || stayed(i) == stayed_now)
        });
        if odds.samples < given.min_samples.max(1) {
            return Some(plain);
        }
        Some(GivenOdds {
            odds,
            conditioned: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600;

    fn hourly(ticks: &[Tick]) -> TickBuckets {
        let mut buckets = TickBuckets::new(HOUR);
        for (i, tick) in ticks.iter().enumerate() {
            buckets.push(i as u64 * HOUR + 10, *tick);
        }
        buckets
    }

    #[test]
    fn the_move_over_a_window_is_close_to_close() {
        let mut buckets = TickBuckets::new(600);
        assert_eq!(buckets.move_ticks(10_000, 1_200), None);
        // Closes 0, 10, 30, 60 in the buckets starting at 0, 600, 1200, 1800.
        for (time, tick) in [(0, 0), (700, 10), (1_300, 30), (1_900, 60)] {
            buckets.push(time, tick);
        }
        // At 2400 the bucket from 1800 has ended: 60 against 30 and 0.
        assert_eq!(buckets.move_ticks(2_400, 600), Some(30));
        assert_eq!(buckets.move_ticks(2_400, 1_800), Some(60));
        // Only buckets that ended count: at 2399 the last one is still open.
        assert_eq!(buckets.move_ticks(2_399, 600), Some(20));
        // Not that much history.
        assert_eq!(buckets.move_ticks(2_400, 2_400), None);
    }

    #[test]
    fn the_band_is_the_lowest_and_highest_tick_of_the_window() {
        let mut buckets = TickBuckets::new(HOUR);
        // Hour 0 closes at 10 after touching 50; hours 1 to 3 close at 20,
        // 5 and 30.
        buckets.push(10, 50);
        buckets.push(20, 10);
        buckets.push(HOUR + 10, 20);
        buckets.push(2 * HOUR + 10, 5);
        buckets.push(3 * HOUR + 10, 30);
        // At hour 4 all four hours have ended.
        assert_eq!(buckets.band_ticks(4 * HOUR, 3 * HOUR), Some((5, 30, 30)));
        // The spike to 50 in the first hour is outside both windows.
        assert_eq!(buckets.band_ticks(4 * HOUR, 2 * HOUR), Some((5, 30, 30)));
        assert_eq!(buckets.band_ticks(3 * HOUR, 2 * HOUR), Some((5, 20, 5)));
        // The hour still filling is left out.
        assert_eq!(buckets.band_ticks(4 * HOUR - 1, 2 * HOUR), Some((5, 20, 5)));
        // A window as long as the history, or none at all, has no band.
        assert_eq!(buckets.band_ticks(4 * HOUR, 4 * HOUR), None);
        assert_eq!(buckets.band_ticks(4 * HOUR, 0), None);
        assert_eq!(TickBuckets::new(HOUR).band_ticks(HOUR, HOUR), None);
    }

    #[test]
    fn efficiency_is_one_for_a_straight_move_and_low_for_a_price_that_comes_back() {
        // Up ten ticks an hour.
        let straight = hourly(&(0..30).map(|i| i * 10).collect::<Vec<Tick>>());
        assert_eq!(straight.efficiency(30 * HOUR, 24 * HOUR, 24), Some(1.0));
        assert_eq!(straight.efficiency(30 * HOUR, 24 * HOUR, 6), Some(1.0));
        // Down just the same.
        let down = hourly(&(0..30).map(|i| -i * 10).collect::<Vec<Tick>>());
        assert_eq!(down.efficiency(30 * HOUR, 24 * HOUR, 24), Some(1.0));
        // Up and down by ten every hour: back where it started.
        let chop = hourly(&(0..30).map(|i| (i % 2) * 10).collect::<Vec<Tick>>());
        assert_eq!(chop.efficiency(30 * HOUR, 24 * HOUR, 24), Some(0.0));
        // Twelve hours up by ten, then twelve flat hours: twelve steps of
        // ten, all one way.
        let half = hourly(&(0..30).map(|i| i.min(17) * 10).collect::<Vec<Tick>>());
        assert_eq!(half.efficiency(30 * HOUR, 24 * HOUR, 24), Some(1.0));
        // Three hours up by ten, then down by ten, repeated: over 24 hours
        // a net of 120 ticks for 240 walked.
        let closes: Vec<Tick> = (0..33)
            .map(|i| (i / 4) * 20 + [0, 10, 20, 30][(i % 4) as usize])
            .collect();
        let saw = hourly(&closes);
        assert_eq!(closes[32] - closes[8], 120);
        assert_eq!(saw.efficiency(33 * HOUR, 24 * HOUR, 24), Some(0.5));
        // Measured in six steps of four hours it only ever rose.
        assert_eq!(saw.efficiency(33 * HOUR, 24 * HOUR, 6), Some(1.0));
        // A flat price went nowhere.
        assert_eq!(
            hourly(&[7; 30]).efficiency(30 * HOUR, 24 * HOUR, 24),
            Some(0.0)
        );
        // Not enough history, no steps, or steps shorter than a bucket.
        assert_eq!(straight.efficiency(30 * HOUR, 30 * HOUR, 24), None);
        assert_eq!(straight.efficiency(30 * HOUR, 24 * HOUR, 0), None);
        assert_eq!(straight.efficiency(30 * HOUR, 12 * HOUR, 24), None);
    }

    #[test]
    fn buckets_keep_the_last_highest_and_lowest_tick_and_fill_gaps() {
        let mut buckets = TickBuckets::new(HOUR);
        buckets.push(HOUR + 5, 100);
        buckets.push(HOUR + 900, 140);
        buckets.push(HOUR + 1_800, 90);
        buckets.push(HOUR + 3_500, 120);
        // Nothing for two hours, then one observation.
        buckets.push(4 * HOUR + 1, 80);
        assert_eq!(buckets.len(), 4);
        assert_eq!(buckets.close, vec![120, 120, 120, 80]);
        assert_eq!(buckets.high, vec![140, 120, 120, 120]);
        assert_eq!(buckets.low, vec![90, 120, 120, 80]);
        assert_eq!(buckets.step(), HOUR);
        assert!(TickBuckets::new(60).is_empty());
    }

    #[test]
    fn odds_count_the_starting_points_that_made_the_move_in_time() {
        // A sawtooth: up 10 an hour for three hours, then back down 30.
        let ticks: Vec<Tick> = (0..40).map(|i| [0, 10, 20, 30][i % 4]).collect();
        let buckets = hourly(&ticks);
        let now = 40 * HOUR;
        // Up 10 within an hour: from 0, 10 and 20 yes; from 30 no.
        let odds = buckets.move_odds(now, 100 * HOUR, 10, HOUR).unwrap();
        assert_eq!(odds.samples, 39);
        assert!((odds.p_hit - 30.0 / 39.0).abs() < 1e-12, "{}", odds.p_hit);
        // Those that missed all started at 30 and fell to 0.
        assert_eq!(odds.drift_if_missed, -30.0);
        // Up 30 within three hours: only from the bottom of the tooth.
        let odds = buckets.move_odds(now, 100 * HOUR, 30, 3 * HOUR).unwrap();
        assert_eq!(odds.samples, 37);
        assert!((odds.p_hit - 10.0 / 37.0).abs() < 1e-12);
        // Down 30 within an hour: only from the top.
        let odds = buckets.move_odds(now, 100 * HOUR, -30, HOUR).unwrap();
        assert!((odds.p_hit - 9.0 / 39.0).abs() < 1e-12, "{}", odds.p_hit);
        // A move that never happened.
        assert_eq!(
            buckets
                .move_odds(now, 100 * HOUR, 31, 3 * HOUR)
                .unwrap()
                .p_hit,
            0.0
        );
        // Down at all within a full tooth: from everywhere but the bottom,
        // and from the bottom the price is back where it was.
        let down = buckets.move_odds(now, 100 * HOUR, -1, 4 * HOUR).unwrap();
        assert_eq!((down.p_hit, down.drift_if_missed), (0.75, 0.0));
        // Up at all within a full tooth: from everywhere but the top.
        let up = buckets.move_odds(now, 100 * HOUR, 1, 4 * HOUR).unwrap();
        assert_eq!((up.p_hit, up.drift_if_missed), (0.75, 0.0));
    }

    #[test]
    fn a_spike_inside_a_bucket_counts_as_reached() {
        let mut buckets = TickBuckets::new(HOUR);
        buckets.push(10, 0);
        buckets.push(HOUR + 10, 50); // spike
        buckets.push(HOUR + 20, 0); // and back within the same hour
        buckets.push(2 * HOUR + 10, 0);
        let odds = buckets
            .move_odds(2 * HOUR + 30, 10 * HOUR, 40, HOUR)
            .unwrap();
        assert_eq!((odds.samples, odds.p_hit), (1, 1.0));
    }

    #[test]
    fn only_the_lookback_is_counted_and_only_complete_horizons() {
        // Flat for 50 hours, then the sawtooth.
        let mut ticks = vec![0; 50];
        ticks.extend((0..40).map(|i| [0, 10, 20, 30][i % 4]));
        let buckets = hourly(&ticks);
        let now = 90 * HOUR;
        let all = buckets.move_odds(now, 1_000 * HOUR, 10, HOUR).unwrap();
        let recent = buckets.move_odds(now, 40 * HOUR, 10, HOUR).unwrap();
        assert_eq!(all.samples, 89);
        assert_eq!(recent.samples, 39);
        assert!(recent.p_hit > all.p_hit);

        // Not enough history for the horizon: no answer.
        assert_eq!(buckets.move_odds(now, 1_000 * HOUR, 10, 200 * HOUR), None);
        assert_eq!(buckets.move_odds(now, 2 * HOUR, 10, 5 * HOUR), None);
        assert_eq!(TickBuckets::new(HOUR).move_odds(now, HOUR, 1, HOUR), None);
        // The bucket still filling at `now` is not used as an end point.
        let early = buckets
            .move_odds(60 * HOUR + 1, 1_000 * HOUR, 10, HOUR)
            .unwrap();
        assert_eq!(early.samples, 59);
    }

    /// Price drops 30 ticks for one hour in every six and is back the next.
    /// Over all starting points, a rise of 30 within the hour came only
    /// after the drops; given that price has just dropped, it always came.
    #[test]
    fn odds_given_a_move_away_count_only_the_starting_points_after_one() {
        let mut ticks: Vec<Tick> = Vec::new();
        for _ in 0..20 {
            ticks.extend([0, 0, 0, 0, -30, 0]);
        }
        // Now: price has just dropped.
        ticks.extend([0, 0, 0, 0, -30]);
        let buckets = hourly(&ticks);
        let now = ticks.len() as u64 * HOUR;
        let plain = buckets.move_odds(now, 1_000 * HOUR, 30, HOUR).unwrap();
        // 124 starting points with an hour after them; the 20 drops among
        // them came back.
        assert_eq!(plain.samples, 124);
        assert!((plain.p_hit - 20.0 / 124.0).abs() < 1e-12, "{plain:?}");

        let given = Given {
            away: HOUR,
            stayed_away: false,
            min_samples: 5,
        };
        let odds = buckets
            .move_odds_given(now, 1_000 * HOUR, 30, HOUR, &given)
            .unwrap();
        assert!(odds.conditioned);
        assert_eq!(odds.odds.samples, 20);
        assert_eq!(odds.odds.p_hit, 1.0);
        assert_eq!(odds.odds.drift_if_missed, 0.0);

        // Too few matching starting points: the plain count.
        let strict = Given {
            min_samples: 21,
            ..given
        };
        let odds = buckets
            .move_odds_given(now, 1_000 * HOUR, 30, HOUR, &strict)
            .unwrap();
        assert!(!odds.conditioned);
        assert_eq!(odds.odds, plain);

        // Flat now: the starting points that had not moved away (flat, or
        // back up after a drop), none of which rose 30 within the hour.
        let mut flat = ticks.clone();
        flat.push(0);
        let buckets = hourly(&flat);
        let now = flat.len() as u64 * HOUR;
        let odds = buckets
            .move_odds_given(now, 1_000 * HOUR, 30, HOUR, &given)
            .unwrap();
        assert!(odds.conditioned);
        assert_eq!(odds.odds.p_hit, 0.0);
        // From hour 1 (hour 0 has no hour before it) to hour 124, all but
        // the 21 drops.
        assert_eq!(odds.odds.samples, 124 - 21);
    }

    /// Two ways of being 30 ticks lower than two hours before: down all the
    /// way (and back up within the hour), or up a tick first (and staying
    /// down). Measured in the volatility over two hours (about 9.6 ticks),
    /// both are more than two units away, and so is the hour after the
    /// second, 31 below its start; every other point is in another bin.
    /// Given the distance alone the 30 such points count, 10 of which came
    /// back. Given also that price stayed away the whole time, as it has
    /// now, the spikes' first hour drops out.
    #[test]
    fn odds_given_price_stayed_away_tell_a_steady_fall_from_a_spike() {
        let mut ticks: Vec<Tick> = Vec::new();
        for _ in 0..10 {
            // Down all the way, then back.
            ticks.extend([0; 30]);
            ticks.extend([-2, -30, 0]);
            // Up a tick, then down, staying there.
            ticks.extend([0; 30]);
            ticks.push(1);
            ticks.extend([-30; 10]);
            ticks.extend([0; 3]);
        }
        // Now: down all the way.
        ticks.extend([0; 30]);
        ticks.extend([-2, -30]);
        let buckets = hourly(&ticks);
        let now = ticks.len() as u64 * HOUR;
        let distance = Given {
            away: 2 * HOUR,
            stayed_away: false,
            min_samples: 5,
        };
        let odds = buckets
            .move_odds_given(now, 10_000 * HOUR, 30, HOUR, &distance)
            .unwrap();
        assert!(odds.conditioned);
        // The ten falls came back; the spikes' two hours did not.
        assert_eq!(odds.odds.samples, 30, "{odds:?}");
        assert!((odds.odds.p_hit - 1.0 / 3.0).abs() < 1e-12);
        // Those that did not ended where they were.
        assert_eq!(odds.odds.drift_if_missed, 0.0);

        let stayed = Given {
            stayed_away: true,
            ..distance
        };
        let odds = buckets
            .move_odds_given(now, 10_000 * HOUR, 30, HOUR, &stayed)
            .unwrap();
        assert!(odds.conditioned);
        assert_eq!((odds.odds.samples, odds.odds.p_hit), (20, 0.5));
        // Unconditionally a rise of 30 within the hour is rare.
        let plain = buckets.move_odds(now, 10_000 * HOUR, 30, HOUR).unwrap();
        assert!(plain.p_hit < 0.03, "{plain:?}");
    }

    #[test]
    fn odds_given_a_state_fall_back_where_nothing_can_be_measured() {
        // A flat price has no volatility to measure a move in.
        let flat = hourly(&[7; 50]);
        let given = Given {
            away: 2 * HOUR,
            stayed_away: true,
            min_samples: 1,
        };
        let plain = flat.move_odds(50 * HOUR, 100 * HOUR, 5, HOUR).unwrap();
        let odds = flat
            .move_odds_given(50 * HOUR, 100 * HOUR, 5, HOUR, &given)
            .unwrap();
        assert!(!odds.conditioned);
        assert_eq!(odds.odds, plain);
        // No move to make, or no history: as the plain count says.
        assert!(
            !flat
                .move_odds_given(50 * HOUR, 100 * HOUR, 0, HOUR, &given)
                .unwrap()
                .conditioned
        );
        assert_eq!(
            TickBuckets::new(HOUR).move_odds_given(HOUR, HOUR, 1, HOUR, &given),
            None
        );
    }

    #[test]
    fn realized_volatility_is_scaled_to_a_day_and_needs_enough_buckets() {
        let mut buckets = TickBuckets::new(600);
        // A tick that alternates up and down by 10 every ten minutes.
        for i in 0..200u64 {
            buckets.push(i * 600, if i % 2 == 0 { 0 } else { 10 });
        }
        let vol = buckets.daily_vol_ticks(200 * 600, 86_400).unwrap();
        // Changes of +10 and -10: a standard deviation of about 10 per
        // bucket, 144 buckets a day.
        assert!((vol / (10.0 * 12.0) - 1.0).abs() < 0.01, "{vol}");
        // A flat price has none.
        let mut flat = TickBuckets::new(600);
        for i in 0..50u64 {
            flat.push(i * 600, 7);
        }
        assert_eq!(flat.daily_vol_ticks(50 * 600, 86_400), Some(0.0));
        // Too little history, or a time before it, gives nothing.
        assert_eq!(flat.daily_vol_ticks(5 * 600, 86_400), None);
        assert_eq!(TickBuckets::new(600).daily_vol_ticks(1_000, 86_400), None);
    }

    #[test]
    fn realized_volatility_can_be_measured_on_fewer_changes() {
        let mut buckets = TickBuckets::new(600);
        for i in 0..4u64 {
            buckets.push(i * 600, if i % 2 == 0 { 0 } else { 10 });
        }
        // Four buckets ended by 2,400 s: three changes of +10, -10, +10.
        let now = 4 * 600;
        assert_eq!(buckets.daily_vol_ticks(now, 86_400), None);
        let vol = buckets.realized_vol_ticks(now, 86_400, 2).unwrap();
        // Their sample variance is (44.4 + 177.8 + 44.4) / 2 = 400 / 3, so
        // a standard deviation of 11.55, times √144 buckets a day.
        let expected = (400.0f64 / 3.0).sqrt() * 12.0;
        assert!((vol - expected).abs() < 1e-9, "{vol} vs {expected}");
        // Two changes are the fewest; fewer asked for still need two.
        assert!(buckets.realized_vol_ticks(3 * 600, 86_400, 2).is_some());
        assert_eq!(buckets.realized_vol_ticks(2 * 600, 86_400, 2), None);
        assert_eq!(buckets.realized_vol_ticks(2 * 600, 86_400, 0), None);
        // The window counts back from now: one bucket's change is too few.
        assert_eq!(buckets.realized_vol_ticks(now, 600, 2), None);
        // Asking for six is what the entry signals measure.
        let mut long = TickBuckets::new(600);
        for i in 0..200u64 {
            long.push(i * 600, (i % 3) as Tick * 4);
        }
        assert_eq!(
            long.realized_vol_ticks(200 * 600, 86_400, MIN_VOL_CHANGES),
            long.daily_vol_ticks(200 * 600, 86_400)
        );
    }
}
