//! Pool ranking metrics, and the option-style readings of a campaign.
//!
//! Implied volatility combines the three things a pool is ranked on: fee tier,
//! volume and in-range liquidity. See `docs/DESIGN.md`, "Pool universe and
//! ranking". The tenor of a range and theta dominance read a campaign the
//! way Panoptic reads a range, as a short option (`docs/PANOPTIC.md`); they
//! are diagnostics in the `campaigns` table and decide nothing.

use crate::Tick;

/// Days used to annualise a daily volatility.
pub const DAYS_PER_YEAR: f64 = 365.0;

/// Annualised implied volatility of a pool or of one zone inside it.
///
/// * `fee` is the fee tier as a fraction (0.0005 for the 0.05% tier).
/// * `volume_per_day` is traded volume per day in the quote token.
/// * `l_sqrt_p` is in-range liquidity times the square root of price, in the
///   quote token. It is the liquidity that is actually in range, not the
///   pool's total.
///
/// Returns `None` when an input is not a positive finite number, so a pool
/// with no in-range liquidity or no volume can never rank.
pub fn implied_vol_annual(fee: f64, volume_per_day: f64, l_sqrt_p: f64) -> Option<f64> {
    let ok = |x: f64| x.is_finite() && x > 0.0;
    if !(ok(fee) && ok(volume_per_day) && ok(l_sqrt_p)) {
        return None;
    }
    Some(2.0 * (fee * volume_per_day / l_sqrt_p).sqrt() * DAYS_PER_YEAR.sqrt())
}

/// A change of `ticks` as a change of the natural log of the price: a tick
/// is a factor of 1.0001, so this is exact. A volatility in ticks becomes a
/// volatility in log price, the unit [`tenor_days`] and the annual
/// volatilities here are in.
pub fn ticks_to_log_price(ticks: f64) -> f64 {
    ticks * 1.0001f64.ln()
}

/// The tenor, in days, of the European option a range of `width_ticks`
/// matches when the price's volatility is `vol_per_day` (the standard
/// deviation of the log price over a day, such as 0.0314 for 60% a year).
///
/// Panoptic's formula ("LPing vs selling options"; `docs/PANOPTIC.md`,
/// "Our widths as tenors"): `T = (2π / σ²) · ((√r − 1) / (√r + 1))²`, with
/// `r = √(upper / lower) = 1.0001^(width / 2)`. At 60% a year a full width
/// of about 1,000 ticks is a day, 2,650 a week and 5,500 a month. A tenor
/// is not an expected stay in the range, and the formula assumes Brownian
/// price.
///
/// `None` for a width that is not positive or a volatility that is not a
/// positive finite number. A signal for results only: it decides nothing.
pub fn tenor_days(width_ticks: Tick, vol_per_day: f64) -> Option<f64> {
    if width_ticks <= 0 || !(vol_per_day.is_finite() && vol_per_day > 0.0) {
        return None;
    }
    let r = 1.0001f64.powf(f64::from(width_ticks) / 2.0);
    let root = r.sqrt();
    let ratio = (root - 1.0) / (root + 1.0);
    Some(2.0 * std::f64::consts::PI / (vol_per_day * vol_per_day) * ratio * ratio)
}

/// Theta dominance (Panoptic's name for it): the share of a position's fees
/// in its fees plus what price did to it, `fees / (fees + |price_pnl|)`.
/// 1 is a position price left alone; near 0, one whose result was price.
/// `None` when both are zero, or for an input that is not a finite number.
pub fn theta_share(fees: f64, price_pnl: f64) -> Option<f64> {
    let whole = fees + price_pnl.abs();
    (fees.is_finite() && whole.is_finite() && whole > 0.0).then(|| fees / whole)
}

/// Converts "value sitting within 1% of the price" into `L * sqrt(P)`.
///
/// Close to the price, the value within a fraction `d` on both sides is about
/// `L * sqrt(P) * d`, so the depth within 1% is one hundredth of `L * sqrt(P)`.
pub fn l_sqrt_p_from_depth_1pct(depth_within_1pct: f64) -> f64 {
    depth_within_1pct * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_design_doc_example() {
        // 0.05% pool, 100 million a day, 5 million within 1% of the price.
        let l_sqrt_p = l_sqrt_p_from_depth_1pct(5_000_000.0);
        let iv = implied_vol_annual(0.0005, 100_000_000.0, l_sqrt_p).unwrap();
        assert!((iv - 0.382).abs() < 0.001, "got {iv}");
    }

    #[test]
    fn squared_iv_is_proportional_to_fees_per_unit_of_in_range_liquidity() {
        let a = implied_vol_annual(0.0005, 1.0e8, 5.0e8).unwrap();
        let b = implied_vol_annual(0.0005, 4.0e8, 5.0e8).unwrap();
        assert!((b / a - 2.0).abs() < 1e-12);
    }

    #[test]
    fn rejects_empty_or_invalid_inputs() {
        assert!(implied_vol_annual(0.0005, 1.0e8, 0.0).is_none());
        assert!(implied_vol_annual(0.0005, 0.0, 5.0e8).is_none());
        assert!(implied_vol_annual(0.0, 1.0e8, 5.0e8).is_none());
        assert!(implied_vol_annual(0.0005, f64::NAN, 5.0e8).is_none());
    }

    #[test]
    fn theta_share_splits_a_result_into_fees_and_price() {
        // Panoptic's ENS: 466% in fees against -371% from price.
        let ens = theta_share(4.66, -3.71).unwrap();
        assert!((ens - 4.66 / 8.37).abs() < 1e-12);
        // The sign of the price result does not matter, only its size.
        assert_eq!(theta_share(1.0, 3.0), theta_share(1.0, -3.0));
        assert_eq!(theta_share(2.0, 0.0), Some(1.0));
        assert_eq!(theta_share(0.0, -5.0), Some(0.0));
        assert_eq!(theta_share(0.0, 0.0), None);
        assert_eq!(theta_share(f64::NAN, 1.0), None);
        assert_eq!(theta_share(1.0, f64::INFINITY), None);
    }

    #[test]
    fn a_tick_is_a_factor_of_one_point_zero_zero_zero_one() {
        assert!((ticks_to_log_price(1.0) - 1.0001f64.ln()).abs() < 1e-18);
        // 10,000 ticks are a factor of about e (1.0001^10,000 = 2.71815).
        assert!((ticks_to_log_price(10_000.0).exp() - 1.0001f64.powi(10_000)).abs() < 1e-9);
        assert_eq!(ticks_to_log_price(0.0), 0.0);
        assert!(ticks_to_log_price(-300.0) < 0.0);
    }

    #[test]
    fn tenors_match_the_table_in_the_panoptic_notes() {
        // 60% a year is 3.14% a day.
        let sigma = 0.6 / DAYS_PER_YEAR.sqrt();
        assert!((sigma - 0.0314).abs() < 0.0001);
        let hour = 1.0 / 24.0;
        for (width, days) in [(205, hour), (1_000, 1.0), (2_650, 7.0), (5_500, 30.0)] {
            let tenor = tenor_days(width, sigma).unwrap();
            assert!(
                (tenor / days - 1.0).abs() < 0.02,
                "{width} ticks: {tenor} days, not about {days}"
            );
        }
    }

    #[test]
    fn a_tenor_shrinks_with_the_square_of_the_volatility_and_grows_with_the_width() {
        let calm = tenor_days(1_000, 0.02).unwrap();
        let wild = tenor_days(1_000, 0.04).unwrap();
        assert!((calm / wild - 4.0).abs() < 1e-9);
        assert!(tenor_days(2_000, 0.02).unwrap() > calm);
        // For narrow ranges the full width is about 8 / √(2π) = 3.19 times
        // σ √T in log price.
        let width = ticks_to_log_price(200.0);
        let tenor = tenor_days(200, 0.03).unwrap();
        let multiple = width / (0.03 * tenor.sqrt());
        assert!((multiple - 8.0 / (2.0 * std::f64::consts::PI).sqrt()).abs() < 0.001);
    }

    #[test]
    fn a_tenor_needs_a_width_and_a_volatility() {
        assert_eq!(tenor_days(0, 0.03), None);
        assert_eq!(tenor_days(-60, 0.03), None);
        assert_eq!(tenor_days(1_000, 0.0), None);
        assert_eq!(tenor_days(1_000, -0.03), None);
        assert_eq!(tenor_days(1_000, f64::NAN), None);
        assert_eq!(tenor_days(1_000, f64::INFINITY), None);
    }
}
