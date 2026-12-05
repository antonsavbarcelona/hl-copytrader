//! End-to-end: the bot's order code (`venue::Venue`, `trades::*`, the wick's cancel settlement) against the fake
//! Hyperliquid of `testkit`: real HTTP, real signing, the API's reply shapes, the matching faked. Each test has its own
//! coins (the family registry in `trades` is process-wide).

use crate::testkit::FakeHl;
use crate::trades;
use crate::wick::{AfterCancel, after_cancel};

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6 * b.abs().max(1.0)
}

// ---------------------------------------------------------------- opening and protecting

#[tokio::test]
async fn a_long_opens_at_market_with_its_stop_and_take_resting() {
    let f = FakeHl::start(&[("E2A", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2A", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    assert!(close(f.position("E2A"), 1.0));
    assert!(close(tr.entry_px, 100.0) && close(tr.stop_px, 90.0) && close(tr.take_px, 105.0));
    let o = f.open_orders("E2A");
    assert_eq!(o.len(), 2, "{o:?}");
    let stop = o.iter().find(|x| x.trigger.is_some()).unwrap();
    let take = o.iter().find(|x| x.trigger.is_none()).unwrap();
    assert!(!stop.buy && stop.reduce && close(stop.trigger.unwrap(), 90.0));
    assert!(!take.buy && take.reduce && close(take.px, 105.0));
    assert_eq!(Some(stop.oid), tr.stop_oid);
    assert_eq!(Some(take.oid), tr.take_oid);
    // the coin's leverage set first: cross at its max
    assert_eq!(f.with(|s| s.leverage.get("E2A").copied()), Some((10, true)));
}

#[tokio::test]
async fn a_short_mirrors_its_stop_above_and_its_take_below() {
    let f = FakeHl::start(&[("E2B", 2, 10, 100.0)]).await;
    let tr = trades::open_market(&f.venue(), "E2B", -2.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    assert!(close(f.position("E2B"), -2.0));
    assert!(close(tr.stop_px, 110.0) && close(tr.take_px, 95.0));
    let o = f.open_orders("E2B");
    assert!(o.iter().any(|x| x.trigger.is_some() && x.buy && x.reduce));
    assert!(o.iter().any(|x| x.trigger.is_none() && x.buy && x.reduce && close(x.px, 95.0)));
}

#[tokio::test]
async fn a_market_order_tries_again_further_through_the_mid() {
    let f = FakeHl::start(&[("E2C", 2, 10, 100.0)]).await;
    f.with(|s| s.ioc_needs = 0.05); // 2% through does not match, 8% does
    let v = f.venue();
    let (got, px, _) = v.market("E2C", 1.0, false).await.unwrap();
    assert!(close(got, 1.0) && close(px, 100.0));
    let n = f.with(|s| s.actions.iter().filter(|a| a["type"] == "order").count());
    assert_eq!(n, 2);
}

#[tokio::test]
async fn a_market_order_with_nothing_within_reach_is_an_error_and_opens_nothing() {
    let f = FakeHl::start(&[("E2D", 2, 10, 100.0)]).await;
    f.with(|s| s.ioc_needs = 0.5);
    let e = trades::open_market(&f.venue(), "E2D", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap_err();
    assert!(format!("{e:#}").contains("not filled"), "{e:#}");
    assert_eq!(f.position("E2D"), 0.0);
    assert!(f.open_orders("E2D").is_empty());
}

#[tokio::test]
async fn a_stop_refused_closes_the_position_again() {
    let f = FakeHl::start(&[("E2E", 2, 10, 100.0)]).await;
    f.with(|s| s.refuse_stops = true);
    let e = trades::open_market(&f.venue(), "E2E", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap_err();
    assert!(format!("{e:#}").contains("closed again"), "{e:#}");
    assert_eq!(f.position("E2E"), 0.0, "never a position without its stop");
    assert!(f.open_orders("E2E").is_empty());
}

#[tokio::test]
async fn an_isolated_hip3_coin_gets_its_stop_inside_the_liquidation() {
    let f = FakeHl::start(&[("xyz:E2F", 2, 10, 100.0)]).await;
    f.with(|s| { s.refuse_cross.insert("xyz:E2F".into()); });
    let v = f.venue();
    let tr = trades::open_market(&v, "xyz:E2F", 1.0, 0.20, Some(0.05), 3600.0).await.unwrap();
    assert_eq!(f.with(|s| s.leverage.get("xyz:E2F").copied()), Some((5, false)));
    // 5x on a 10x coin liquidates ~15% away: the 20% stop comes in to 90% of it, 13.5%
    assert!(close(tr.stop_px, 86.5), "{}", tr.stop_px);
    assert_eq!(v.stop_cap("xyz:E2F").map(|x| (x * 1000.0).round()), Some(135.0));
}

#[tokio::test]
async fn the_take_comes_from_the_price_expected_when_the_fill_was_worse() {
    let f = FakeHl::start(&[("E2G", 2, 10, 100.0)]).await;
    let tr = trades::open_market_at(&f.venue(), "E2G", 1.0, 0.10, Some(0.05), 3600.0, 99.0).await.unwrap();
    assert!(close(tr.entry_px, 100.0));
    assert!(close(tr.take_px, 103.95), "{}", tr.take_px);
    assert!(close(tr.stop_px, 90.0), "the stop stays from the fill");
}

#[tokio::test]
async fn a_fill_better_than_expected_keeps_the_take_from_the_fill() {
    let f = FakeHl::start(&[("E2G2", 2, 10, 100.0)]).await;
    let tr = trades::open_market_at(&f.venue(), "E2G2", 1.0, 0.10, Some(0.05), 3600.0, 101.0).await.unwrap();
    assert!(close(tr.take_px, 105.0), "{}", tr.take_px);
    let s = trades::open_market_at(&f.venue(), "E2G2", -0.0, 0.10, Some(0.05), 3600.0, 101.0).await;
    assert!(s.is_err(), "a zero size is refused, not sent");
}

#[tokio::test]
async fn a_margin_refusal_takes_the_weakest_resting_orders_off_and_tries_once_more() {
    let f = FakeHl::start(&[("E2H", 2, 10, 100.0), ("E2H2", 2, 10, 50.0)]).await;
    let v = f.venue();
    let bid = match v.limit("E2H2", 1.0, 45.0, false, "Gtc").await.unwrap() {
        crate::venue::Placed::Resting(o) => o,
        _ => panic!("the bid should rest"),
    };
    crate::venue::set_release(vec![("E2H2".into(), bid, 1_000.0)]);
    f.with(|s| s.margin_refusals = 1);
    let (got, _, _) = v.market("E2H", 1.0, false).await.unwrap();
    assert!(close(got, 1.0));
    assert_eq!(f.order(bid).unwrap().status, "canceled");
    // a move to the shorts' sub-account refused for the balance (the live account's USDC held by its bids): the
    // weakest bid off on the live account (not for the sub-account), then sent once more (here: one test, the list global)
    let bid2 = match v.limit("E2H2", 1.0, 44.0, false, "Gtc").await.unwrap() {
        crate::venue::Placed::Resting(o) => o,
        _ => panic!("the bid should rest"),
    };
    crate::venue::set_release(vec![("E2H2".into(), bid2, 1_000.0)]);
    f.with(|s| s.balance_refusals = 1);
    // the fake's one book of positions: the live account's long is not the sub-account's
    f.with(|s| { s.account_value = Some(0.0); s.positions.clear(); });
    let sub = crate::sub::venue(&v).unwrap();
    let m = crate::sub::Mover::for_test(&f.base, "0x00000000000000000000000000000000000000aa");
    let n = f.with(|s| s.bodies.len());
    crate::sub::fund(&sub, Some(&m), 50.0).await.unwrap();
    assert_eq!(f.order(bid2).unwrap().status, "canceled");
    let sent = f.with(|s| s.bodies[n..].to_vec());
    let cancel = sent.iter().find(|b| b["action"]["type"] == "cancel").expect("cancelled");
    assert!(cancel["vaultAddress"].is_null(), "the live account's bid: {cancel}");
    assert_eq!(sent.iter().filter(|b| b["action"]["type"] == "sendAsset").count(), 2, "refused, then sent");
    // refused again right after the cancels (a "null"): tried once more
    f.with(|s| { s.balance_refusals = 2; s.account_value = Some(0.0); });
    crate::sub::fund(&sub, Some(&m), 50.0).await.unwrap();
    assert_eq!(f.with(|s| s.account_value), Some(53.0));
    assert_eq!(f.with(|s| s.account_value), Some(53.0));
    crate::venue::set_release(vec![]);
}

#[tokio::test]
async fn a_post_only_order_that_would_cross_is_refused() {
    let f = FakeHl::start(&[("E2I", 2, 10, 100.0)]).await;
    let e = f.venue().limit("E2I", 1.0, 101.0, false, "Alo").await.unwrap_err();
    assert!(format!("{e:#}").contains("not placed"), "{e:#}");
    assert_eq!(f.position("E2I"), 0.0);
}

#[tokio::test]
async fn a_reduce_only_market_order_with_nothing_held_does_not_open_one() {
    let f = FakeHl::start(&[("E2J", 2, 10, 100.0)]).await;
    assert!(f.venue().market("E2J", -1.0, true).await.is_err());
    assert_eq!(f.position("E2J"), 0.0);
}

// ---------------------------------------------------------------- how a trade ends

#[tokio::test]
async fn the_take_fills_and_the_trade_ends_at_the_take_its_stop_cancelled() {
    let f = FakeHl::start(&[("E2K", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2K", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2K", 106.0);
    assert_eq!(f.position("E2K"), 0.0);
    let (why, px) = trades::gone(&v, &tr, 0.0, "e2e").await.unwrap();
    assert_eq!(why, "take");
    assert!(close(px, 105.0));
    assert!(f.open_orders("E2K").is_empty(), "the stop must not stay behind");
}

#[tokio::test]
async fn the_stop_fires_and_the_trade_ends_at_its_fill_the_take_cancelled() {
    let f = FakeHl::start(&[("E2L", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2L", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2L", 88.0);
    assert_eq!(f.position("E2L"), 0.0);
    let (why, px) = trades::gone(&v, &tr, 0.0, "e2e").await.unwrap();
    assert_eq!(why, "stop");
    assert!(close(px, 88.0), "{px}");
    assert!(f.open_orders("E2L").is_empty(), "the take must not stay behind");
}

#[tokio::test]
async fn a_position_closed_by_hand_is_told_manual_and_both_orders_come_off() {
    let f = FakeHl::start(&[("E2M", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2M", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2M", 101.0);
    f.hand_trade("E2M", -1.0);
    let (why, px) = trades::gone(&v, &tr, 0.0, "e2e").await.unwrap();
    assert_eq!(why, "manual");
    assert!(close(px, 101.0), "{px}");
    assert!(f.open_orders("E2M").is_empty());
}

#[tokio::test]
async fn a_take_filled_in_part_closes_the_rest_at_market() {
    let f = FakeHl::start(&[("E2N", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2N", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2N", 104.0);
    f.partial_fill(tr.take_oid.unwrap(), 0.4);
    let held = f.position("E2N");
    assert!(close(held, 0.6));
    let (why, _) = trades::gone(&v, &tr, held, "e2e").await.unwrap();
    assert_eq!(why, "take");
    assert_eq!(f.position("E2N"), 0.0, "the rest closed at market");
    assert!(f.open_orders("E2N").is_empty(), "the take's rest and the stop cancelled");
}

#[tokio::test]
async fn a_take_whose_status_lags_is_still_read_as_the_take() {
    let f = FakeHl::start(&[("E2O", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2O", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.with(|s| { s.status_lag.insert(tr.take_oid.unwrap(), 2); });
    f.set_mid("E2O", 106.0);
    let (why, px) = trades::gone(&v, &tr, 0.0, "e2e").await.unwrap();
    assert_eq!(why, "take");
    assert!(close(px, 105.0));
}

#[tokio::test]
async fn closing_on_time_cancels_both_orders_then_sells_at_market() {
    let f = FakeHl::start(&[("E2P", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2P", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2P", 102.0);
    let px = trades::close(&v, &tr).await.unwrap();
    assert!(close(px, 102.0));
    assert_eq!(f.position("E2P"), 0.0);
    assert!(f.open_orders("E2P").is_empty());
}

#[tokio::test]
async fn closing_on_time_a_position_already_gone_ends_it_at_its_close_price_not_for_ever() {
    // the rsidip ZRO of 2026-11-10: out at 09:15 (the exit's reply lost), the exit retried each poll for hours
    let f = FakeHl::start(&[("E2V", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2V", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2V", 101.0);
    f.hand_trade("E2V", -1.0);
    f.set_mid("E2V", 103.0);
    let px = trades::close(&v, &tr).await.unwrap();
    assert!(close(px, 101.0), "its close fill's price: {px}");
    assert!(close(f.position("E2V"), 0.0), "no short opened");
    assert!(f.open_orders("E2V").is_empty());

    // the close's own reply lost after it filled: ended, not an error
    let f = FakeHl::start(&[("E2W", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2W", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.set_mid("E2W", 102.0);
    f.with(|s| s.lose_order = 1);
    assert!(close(trades::close(&v, &tr).await.unwrap(), 102.0));
    assert!(close(f.position("E2W"), 0.0));

    // still held and the sell refused: an error (tried again on the next poll)
    let f = FakeHl::start(&[("E2X", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2X", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    f.with(|s| s.ioc_needs = 0.5);
    assert!(trades::close(&v, &tr).await.is_err());
    assert!(close(f.position("E2X"), 1.0));
}

#[tokio::test]
async fn a_trade_still_held_is_not_ended() {
    let f = FakeHl::start(&[("E2Q", 2, 10, 100.0)]).await;
    let v = f.venue();
    let tr = trades::open_market(&v, "E2Q", 1.0, 0.10, Some(0.05), 3600.0).await.unwrap();
    assert!(trades::gone(&v, &tr, 1.0, "e2e").await.is_none());
    assert_eq!(f.open_orders("E2Q").len(), 2);
}

// ---------------------------------------------------------------- the wick's bids (2026-11-09, xyz:HIMS)

#[tokio::test]
async fn a_bid_filled_just_before_its_cancel_is_kept_while_its_status_lags_then_settled_as_filled() {
    let f = FakeHl::start(&[("xyz:E2R", 2, 10, 100.0)]).await;
    let v = f.venue();
    f.with(|s| s.lag_next_order = 2); // its status says "open, nothing filled" for two reads
    let oid = match v.limit("xyz:E2R", 1.0, 96.0, false, "Gtc").await.unwrap() {
        crate::venue::Placed::Resting(o) => o,
        _ => panic!("the bid should rest"),
    };
    f.set_mid("xyz:E2R", 95.0); // filled
    assert!(close(f.position("xyz:E2R"), 1.0));
    v.cancel("xyz:E2R", oid).await; // too late: refused, logged
    // the read right after the cancel lags: the bid must not be dropped
    assert_eq!(after_cancel(&v.filled(oid).await), AfterCancel::Keep);
    assert_eq!(after_cancel(&v.filled(oid).await), AfterCancel::Keep);
    // the next check sees the fill: the trade with its stop and take
    assert_eq!(after_cancel(&v.filled(oid).await), AfterCancel::Filled(1.0));
}

#[tokio::test]
async fn a_bid_cancelled_with_nothing_filled_goes_off_the_book() {
    let f = FakeHl::start(&[("xyz:E2S", 2, 10, 100.0)]).await;
    let v = f.venue();
    let oid = match v.limit("xyz:E2S", 1.0, 96.0, false, "Gtc").await.unwrap() {
        crate::venue::Placed::Resting(o) => o,
        _ => panic!("the bid should rest"),
    };
    v.cancel("xyz:E2S", oid).await;
    assert_eq!(after_cancel(&v.filled(oid).await), AfterCancel::Gone);
    assert_eq!(f.position("xyz:E2S"), 0.0);
}

#[tokio::test]
async fn a_bid_filled_in_part_before_its_cancel_is_the_part_traded() {
    let f = FakeHl::start(&[("xyz:E2T", 2, 10, 100.0)]).await;
    let v = f.venue();
    let oid = match v.limit("xyz:E2T", 1.0, 96.0, false, "Gtc").await.unwrap() {
        crate::venue::Placed::Resting(o) => o,
        _ => panic!("the bid should rest"),
    };
    f.partial_fill(oid, 0.3);
    v.cancel("xyz:E2T", oid).await;
    match after_cancel(&v.filled(oid).await) {
        AfterCancel::Filled(x) => assert!(close(x, 0.3), "{x}"),
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn an_unknown_order_status_is_kept_not_dropped() {
    let f = FakeHl::start(&[("E2U", 2, 10, 100.0)]).await;
    let r = f.venue().filled(999_999).await;
    assert!(r.is_err());
    assert_eq!(after_cancel(&r), AfterCancel::Keep);
}

// ---------------------------------------------------------------- the request limit's top-up

#[test]
fn a_top_up_only_when_low_bounded_by_the_side_and_the_day() {
    use crate::venue::{RATE_RESERVE, TOPUP_DAY_MAX_USD, TOPUP_SIDE_MAX_USD, TOPUP_TARGET, topup_side_usd};
    assert_eq!(topup_side_usd(RATE_RESERVE, 0.0), None);
    assert_eq!(topup_side_usd(RATE_RESERVE + 500, 0.0), None);
    // 2026-11-10: 1 070 over: to the target, at most one side's max
    assert_eq!(topup_side_usd(-1070, 0.0), Some((TOPUP_TARGET + 1070) as f64 / 2.0));
    assert_eq!(topup_side_usd(-3000, 0.0), Some(TOPUP_SIDE_MAX_USD));
    assert_eq!(topup_side_usd(1900, 0.0), Some((TOPUP_TARGET - 1900) as f64 / 2.0));
    // the day's volume spent: what is left of it, nothing under the exchange's minimum
    assert_eq!(topup_side_usd(0, TOPUP_DAY_MAX_USD - 1000.0), Some(500.0));
    assert_eq!(topup_side_usd(0, TOPUP_DAY_MAX_USD - 10.0), None);
    assert_eq!(topup_side_usd(0, TOPUP_DAY_MAX_USD), None);
}

// One test, in order: the top-up's coins are BTC / ETH and the family registry is process-wide.
#[tokio::test]
async fn a_top_up_never_leaves_a_position_nor_touches_a_coin_in_use() {
    let start = || FakeHl::start(&[("BTC", 5, 40, 100000.0), ("ETH", 4, 25, 3000.0)]);
    let orders = |f: &FakeHl| f.with(|s| s.actions.iter().filter(|a| a["type"] == "order").map(|a| (a["orders"][0]["a"].as_u64().unwrap(), a["orders"][0]["r"].as_bool().unwrap())).collect::<Vec<_>>());

    // clean: BTC bought, sold back reduce-only, flat
    let f = start().await;
    let vol = crate::venue::topup(&f.venue(), 1000.0).await.unwrap();
    assert!(close(vol, 2000.0), "{vol}");
    assert!(close(f.position("BTC"), 0.0) && close(f.position("ETH"), 0.0));
    assert_eq!(orders(&f), vec![(0, false), (0, true)]);
    assert!(!trades::registered("BTC"), "the registry let go");

    // a strategy's BTC short: ETH used, the short untouched
    let f = start().await;
    f.hand_trade("BTC", -0.01);
    assert!(close(crate::venue::topup(&f.venue(), 300.0).await.unwrap(), 600.0));
    assert!(close(f.position("BTC"), -0.01) && close(f.position("ETH"), 0.0));
    // and a wick bid resting on ETH: nothing traded at all
    let v = f.venue();
    v.limit("ETH", 0.1, 2500.0, false, "Alo").await.unwrap();
    let before = orders(&f).len();
    assert_eq!(crate::venue::topup(&v, 300.0).await.unwrap(), 0.0);
    assert_eq!(orders(&f).len(), before);
    assert!(close(f.position("BTC"), -0.01) && close(f.position("ETH"), 0.0));

    // a strategy's trade on BTC in the registry (its order not yet on the exchange): ETH used
    let f = start().await;
    trades::register("BTC", "test_strategy", 10.0, -1.0);
    assert!(close(crate::venue::topup(&f.venue(), 300.0).await.unwrap(), 600.0));
    trades::unregister("BTC", "test_strategy");
    assert!(close(f.position("BTC"), 0.0) && close(f.position("ETH"), 0.0));

    // the buy's reply lost after it filled: the position read and sold back
    let f = start().await;
    f.with(|s| s.lose_order = 1);
    assert!(crate::venue::topup(&f.venue(), 1000.0).await.unwrap() > 0.0);
    assert!(close(f.position("BTC"), 0.0), "{}", f.position("BTC"));

    // the buy refused outright: nothing open, an error
    let f = start().await;
    f.with(|s| s.ioc_needs = 0.5);
    assert!(crate::venue::topup(&f.venue(), 1000.0).await.is_err());
    assert!(close(f.position("BTC"), 0.0));
    assert!(!trades::registered("BTC"));

    // the sell's reply lost after it filled: seen flat on the next look, not sold twice
    let f = start().await;
    f.with(|s| s.lose_order = 2);
    assert!(crate::venue::topup(&f.venue(), 1000.0).await.unwrap() > 0.0);
    assert!(close(f.position("BTC"), 0.0));
    let sells = orders(&f).iter().filter(|o| o.1).count();
    assert_eq!(sells, 1, "sold once: {:?}", orders(&f));
}

// ---------------------------------------------------------------- a bid moved in one request (modify)

#[tokio::test]
async fn a_bid_moves_in_one_request_to_its_new_price() {
    let f = FakeHl::start(&[("E2Y", 2, 10, 100.0)]).await;
    let v = f.venue();
    let crate::venue::Placed::Resting(old) = v.limit("E2Y", 1.0, 92.0, false, "Alo").await.unwrap() else { panic!() };
    let n = f.with(|s| s.actions.len());
    let new = v.modify("E2Y", old, 1.2, 91.5, "Alo").await.unwrap();
    assert_eq!(f.with(|s| s.actions.len()) - n, 1, "one request");
    let o = f.open_orders("E2Y");
    assert_eq!(o.len(), 1, "{o:?}");
    assert_eq!(o[0].oid, new);
    assert!(close(o[0].px, 91.5) && close(o[0].left, 1.2) && o[0].buy);
    assert_eq!(f.order(old).unwrap().status, "canceled");

    // an ask the mirror
    let crate::venue::Placed::Resting(ask) = v.limit("E2Y", -1.0, 108.0, false, "Alo").await.unwrap() else { panic!() };
    let new = v.modify("E2Y", ask, -1.0, 108.5, "Alo").await.unwrap();
    assert!(f.order(new).is_some_and(|o| !o.buy && close(o.px, 108.5)));
}

#[tokio::test]
async fn a_move_keeping_its_oid_or_with_a_bare_reply_still_knows_its_order() {
    let f = FakeHl::start(&[("E2Z", 2, 10, 100.0)]).await;
    let v = f.venue();
    f.with(|s| s.modify_keeps_oid = true);
    let crate::venue::Placed::Resting(old) = v.limit("E2Z", 1.0, 92.0, false, "Alo").await.unwrap() else { panic!() };
    assert_eq!(v.modify("E2Z", old, 1.0, 91.0, "Alo").await.unwrap(), old);
    assert!(close(f.order(old).unwrap().px, 91.0));

    f.with(|s| { s.modify_keeps_oid = false; s.modify_bare_reply = true; });
    let new = v.modify("E2Z", old, 1.0, 90.0, "Alo").await.unwrap();
    assert_ne!(new, old);
    assert!(f.order(new).is_some_and(|o| o.status == "open" && close(o.px, 90.0)));
}

#[tokio::test]
async fn a_bid_filled_or_crossing_is_not_moved_and_nothing_new_rests() {
    let f = FakeHl::start(&[("E3A", 2, 10, 100.0)]).await;
    let v = f.venue();
    // filled before the move (a wick through it): refused, nothing new placed, the fill stays the bid's
    let crate::venue::Placed::Resting(old) = v.limit("E3A", 1.0, 92.0, false, "Alo").await.unwrap() else { panic!() };
    f.set_mid("E3A", 91.0);
    f.set_mid("E3A", 95.0);
    assert!(v.modify("E3A", old, 1.0, 93.0, "Alo").await.is_err());
    assert!(f.open_orders("E3A").is_empty());
    assert!(close(f.position("E3A"), 1.0));
    assert!(close(v.filled(old).await.unwrap().0, 1.0), "the settlement still sees the fill");

    // a new price through the book (post-only): refused, the old bid still resting
    let crate::venue::Placed::Resting(b) = v.limit("E3A", 1.0, 90.0, false, "Alo").await.unwrap() else { panic!() };
    assert!(v.modify("E3A", b, 1.0, 96.0, "Alo").await.is_err());
    let o = f.open_orders("E3A");
    assert!(o.len() == 1 && o[0].oid == b && close(o[0].px, 90.0), "{o:?}");
}

#[tokio::test]
async fn a_hip3_bid_moved_with_a_bare_reply_is_found_on_its_own_dex_not_placed_twice() {
    // 2026-11-10: the moved xyz bids looked up on the main dex, not found, placed again on top of themselves
    let f = FakeHl::start(&[("xyz:E3B", 2, 10, 100.0)]).await;
    let v = f.venue();
    f.with(|s| s.modify_bare_reply = true);
    let crate::venue::Placed::Resting(old) = v.limit("xyz:E3B", 1.0, 92.0, false, "Alo").await.unwrap() else { panic!() };
    let new = v.modify("xyz:E3B", old, 1.0, 91.0, "Alo").await.unwrap();
    let o = f.open_orders("xyz:E3B");
    assert_eq!(o.len(), 1, "{o:?}");
    assert_eq!(o[0].oid, new);
    assert!(close(o[0].px, 91.0));
}
