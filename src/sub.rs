//! The shorts' sub-account (2026-11-21, the user's call: "шорты будем только на саб аккаунте открывать"): the squeeze
//! short (and from 2026-11-22 the breakout short) trades on the sub-account `SHORT_ACCOUNT` ("short", the live account's), so a short no longer meets the long
//! another strategy holds on the coin (Hyperliquid nets one position a coin an account: 2026-11 CASHCAT +34%, ZEC +18%
//! skipped behind the RSI dip's / dip's longs; V427: the other side free +1..2% on Binance, +7% on HL 2025-26 at 2%).
//!
//! The money: the live account is unified (one USDC: a `subAccountTransfer` is refused there, "Action disabled when
//! unified account is active"), and its API wallet (`LIVE_KEY`) trades for the sub-account but moves no money. So the
//! account's own key (`MAIN_KEY`) signs a `sendAsset`: the live account's spot USDC to the sub-account's perps before a
//! short (`fund`: its margin and its loss to the resting stop over what is free there; refused for the balance, the
//! live account's weakest resting orders taken off for it and once more), the sub-account's free USDC
//! over `keep` back after (`sweep`). Without `MAIN_KEY` nothing moves: a short goes on what is there, or is skipped and
//! told. Each move is told in the chat.
//!
//! The family counts both accounts: the equity (the risk a trade, the 40% cap, the guard) is the live account's plus the
//! sub-account's (`equity`), the open risk all trades', and a coin's place (`trades::can_open`) only the same
//! account's trades (a short here takes no long's place there).

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::api::num;
use crate::exchange::{Exchange, SendAsset};
use crate::log;
use crate::venue::Venue;

/// The sub-account "short" of the live account 0xfe19..2719 (made 2026-11-21 by the user; checked that day: the API
/// wallet's order and cancel for it went through, `sendAsset` by the account's key both ways).
pub(crate) const SHORT_ACCOUNT: &str = "0x123644e79020f028a0cd11886598fd6a403be4f4";
/// The strategies trading on it (the breakout short from 2026-11-22, the user's call: every short there).
const KINDS: &[&str] = &["squeeze_short", "breakout_short"];
/// USDC as `sendAsset` names it (the spot token 0).
const USDC: &str = "USDC:0x6d1e7cde53ba9467b783cb7c530ce054";
/// A move under this is not worth a transfer.
const MIN_MOVE: f64 = 5.0;
/// Moved over the shortfall: the margin's rounding and a mark's move between the read and the order.
const PAD: f64 = 1.05;
/// Between the tries of a move refused for the balance (the cancels settling).
#[cfg(not(test))]
const RETRY_MS: u64 = 1000;
#[cfg(test)]
const RETRY_MS: u64 = 1;

/// Whether `kind` trades on the sub-account.
pub(crate) fn on_sub(kind: &str) -> bool {
    KINDS.contains(&kind)
}

/// What the sub-account keeps free for the trades open there: each one's loss to its stop taken twice (a stop filled
/// at market past it, a gap), over every strategy trading there (the family's registry): one strategy's sweep leaves
/// the other's.
pub(crate) fn held() -> f64 {
    2.0 * crate::trades::open_risk_of(on_sub)
}

#[cfg(not(test))]
static EQUITY: std::sync::Mutex<f64> = std::sync::Mutex::new(0.0);
#[cfg(test)]
thread_local! {
    static EQUITY: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// The sub-account's equity as last read (0 before), the moves since added.
pub(crate) fn equity() -> f64 {
    #[cfg(not(test))]
    return *EQUITY.lock().unwrap();
    #[cfg(test)]
    return EQUITY.with(|e| e.get());
}

pub(crate) fn set_equity(x: f64) {
    if x >= 0.0 {
        #[cfg(not(test))]
        {
            *EQUITY.lock().unwrap() = x;
        }
        #[cfg(test)]
        EQUITY.with(|e| e.set(x));
    }
}

fn add_equity(dx: f64) {
    set_equity((equity() + dx).max(0.0));
}

/// The sub-account's venue: the live one's key acting for `SHORT_ACCOUNT`.
pub(crate) fn venue(main: &Venue) -> Result<Venue> {
    main.for_sub(SHORT_ACCOUNT)
}

/// The account's own key (`MAIN_KEY`, the live account's: it alone signs a money move), on the live venue's server.
#[derive(Clone)]
pub(crate) struct Mover {
    ex: Exchange,
    /// The live account (the money's home).
    main: String,
}

impl Mover {
    /// From `MAIN_KEY` (None: unset or empty) for the live account `main`, on `base`.
    pub(crate) fn from_env(base: &str, main: &str) -> Result<Option<Mover>> {
        let Some(key) = std::env::var("MAIN_KEY").ok().filter(|k| !k.trim().is_empty()) else { return Ok(None) };
        Ok(Some(Mover { ex: Exchange::new(base, &key).context("MAIN_KEY")?, main: main.to_lowercase() }))
    }

    #[cfg(test)]
    pub(crate) fn for_test(base: &str, main: &str) -> Mover {
        Mover { ex: Exchange::new(base, crate::testkit::KEY).unwrap(), main: main.to_string() }
    }

    async fn send(&self, t: SendAsset) -> Result<()> {
        self.ex.send_asset(t).await.map(|_| ())
    }
}

/// A $ amount as `sendAsset` takes it (cents, no float tail).
fn amount(x: f64) -> String {
    let s = format!("{:.2}", (x * 100.0).floor() / 100.0);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Whether the sub-account is unified (one USDC on spot for every dex: 2026-12-03 it was, the perps' withdrawable ~$1
/// and account value ~$70 - the positions' margin - while $568 of its $637 USDC lay free; each short sent its whole
/// need over again, the live account ran dry ("Insufficient balance"), nothing swept back, and the family's equity
/// (the guard: a 38% drawdown read, the risk cut) counted it at $70). Unread: as not.
pub(crate) async fn unified(v: &Venue) -> bool {
    v.ex.info(json!({"type": "userAbstraction", "user": v.account})).await.map(|x| x == "unifiedAccount").unwrap_or(false)
}

/// The sub-account's free USDC and value, and whether it is unified: unified, its spot USDC less the hold, and the
/// spot USDC itself as the value (the open profit in it: 2026-12-05 13:19 $229 with +$167 open, the exchange's
/// account value $231; `venue::equity_of`'s perps' value + the free read $326 at 13:04 against $260); else its perps'
/// withdrawable and account value.
async fn free(v: &Venue) -> Result<(f64, f64, bool)> {
    if unified(v).await {
        let spot = v.ex.info(json!({"type": "spotClearinghouseState", "user": v.account})).await?;
        let (total, hold) = spot["balances"].as_array().into_iter().flatten().find(|b| b["coin"] == "USDC")
            .map_or((0.0, 0.0), |b| (num(&b["total"]), num(&b["hold"])));
        return Ok(((total - hold).max(0.0), total, true));
    }
    let st = v.ex.info(json!({"type": "clearinghouseState", "user": v.account})).await?;
    Ok((num(&st["withdrawable"]), num(&st["marginSummary"]["accountValue"]), false))
}

/// At least `need` $ free on the sub-account `v` before a trade: the shortfall (and `PAD`) sent from the live account's
/// spot by `m`; Err (the trade skipped) when it is short and nothing may move or the move failed.
pub(crate) async fn fund(v: &Venue, m: Option<&Mover>, need: f64) -> Result<()> {
    let (have, value, _) = room(v).await?;
    set_equity(value);
    if have >= need {
        return Ok(());
    }
    let Some(m) = m else {
        bail!("на шорт-аккаунте свободно ${have:.0}, нужно ${need:.0}; MAIN_KEY не задан, перевести не могу");
    };
    let x = ((need - have) * PAD).max(MIN_MOVE).ceil();
    let send = || m.send(SendAsset { destination: v.account.clone(), source_dex: "spot".into(), destination_dex: String::new(), token: USDC.into(),
        amount: amount(x), from_sub_account: String::new(), nonce: 0 });
    match send().await {
        // the live account's USDC held by the wick's resting orders (2026-12-03: $1,025 of $1,074 held, BNB / EIGEN's
        // breakout shorts skipped): the weakest of them off for it, then once more, as a market entry there does
        Err(e) if crate::venue::no_balance(&format!("{e:#}")) => {
            // 1.5x: by hand that day the bids' margin as counted freed ~$310, the spot's free USDC rose ~$237
            let freed = v.for_main(&m.main).release(x * 1.5).await;
            log!("sub: no balance for ${x:.0} to the short account: {freed:.2} of the resting orders' margin taken off, once more");
            // the send right after the cancels answered "null" (2026-12-03 20:01 LINK / ADA: not made; 12:01 one made):
            // a second for the cancels to settle, the sub-account read before each try (a send made after all: done)
            let mut last = None;
            for _ in 0..3 {
                tokio::time::sleep(std::time::Duration::from_millis(RETRY_MS)).await;
                if room(v).await.is_ok_and(|(h, _, _)| h >= need) {
                    last = None;
                    break;
                }
                match send().await {
                    Ok(_) => {
                        last = None;
                        break;
                    }
                    Err(e) => {
                        log!("sub: the move to the short account once more: {e:#}");
                        last = Some(e);
                    }
                }
            }
            if let Some(e) = last {
                return Err(e).context("перевод на шорт-аккаунт");
            }
        }
        r => r.context("перевод на шорт-аккаунт")?,
    }
    add_equity(x);
    log!("sub: ${x:.0} to the short account (free ${have:.2}, need ${need:.2})");
    crate::notify::send(format!("💸 на шорт-аккаунт ${x:.0} с основного (там было свободно ${have:.0}, нужно ${need:.0})"));
    Ok(())
}

/// A position with no resting stop on the book is taken to lose this share of its notional (the worst case read).
const NO_STOP_LOSS: f64 = 0.3;

/// What the positions on `v`'s account lose from the mark to their resting stops (the farthest trigger against each;
/// none: `NO_STOP_LOSS` of the notional), as the exchange has them now. The free USDC holds each one's open profit, so
/// a move out leaves the account short of its margin once the price goes back (2026-12-05 13:28: after a restart the
/// breakout short's sweep, the squeeze shorts not yet in the registry, kept $6 and moved $127 of LINK / ADA / WLD's
/// +$150 open profit out; at 17:23 a 5% bounce and the exchange liquidated all three, the stops 25% away).
async fn to_stops(v: &Venue) -> Result<f64> {
    let st = v.ex.info(json!({"type": "clearinghouseState", "user": v.account})).await?;
    let pos: Vec<(String, f64, f64)> = st["assetPositions"].as_array().into_iter().flatten().filter_map(|p| {
        let q = &p["position"];
        let s = num(&q["szi"]);
        (s != 0.0).then(|| (q["coin"].as_str().unwrap_or("").to_string(), s, num(&q["positionValue"]) / s.abs()))
    }).collect();
    if pos.is_empty() {
        return Ok(0.0);
    }
    let orders = v.ex.info(json!({"type": "frontendOpenOrders", "user": v.account})).await?;
    let orders = orders.as_array().cloned().unwrap_or_default();
    Ok(pos.iter().map(|(c, s, mark)| {
        let worst = orders.iter().filter(|o| o["coin"] == c.as_str() && o["isTrigger"].as_bool() == Some(true)
                && (o["side"] == "B") == (*s < 0.0))
            .map(|o| s.abs() * (num(&o["triggerPx"]) - mark) * -s.signum())
            .filter(|l| *l > 0.0)
            .fold(None, |a: Option<f64>, l| Some(a.map_or(l, |a| a.max(l))));
        worst.unwrap_or(NO_STOP_LOSS * s.abs() * mark)
    }).sum())
}

/// What is free on the sub-account for new trades and for `held` (the open trades' losses to their stops as the
/// registry has them, which callers count in their `need` / `keep`): the free USDC less what the open positions lose
/// from the mark to their resting stops on the exchange (`to_stops`), `held` added back; its value; unified.
async fn room(v: &Venue) -> Result<(f64, f64, bool)> {
    let (have, value, unified) = free(v).await?;
    Ok((have - to_stops(v).await? + held(), value, unified))
}

/// The sub-account's free USDC over `keep` back to the live account's spot (a move under `MIN_MOVE` not made); the $
/// moved. Nothing without `m`. Never what the open positions need to reach their resting stops (`to_stops`, from the
/// exchange: not the registry, not the entry) over `keep` less the open trades' own (`held`): a new trade's room.
pub(crate) async fn sweep(v: &Venue, m: Option<&Mover>, keep: f64) -> Result<f64> {
    let (have, value, unified) = room(v).await?;
    set_equity(value);
    let Some(m) = m else { return Ok(0.0) };
    let x = ((have - keep).min(value - keep) * 100.0).floor() / 100.0;
    if x < MIN_MOVE {
        return Ok(0.0);
    }
    m.send(SendAsset { destination: m.main.clone(),
        // a unified one sends from its spot only (2026-12-03: "Unified account only supports sending assets through spot")
        source_dex: if unified { "spot".into() } else { String::new() }, destination_dex: "spot".into(), token: USDC.into(),
        amount: amount(x), from_sub_account: v.account.clone(), nonce: 0 }).await.context("возврат с шорт-аккаунта")?;
    add_equity(-x);
    log!("sub: ${x:.2} back to the main account (free ${have:.2}, kept ${keep:.2})");
    crate::notify::send(format!("💸 с шорт-аккаунта ${x:.0} обратно на основной (оставил ${keep:.0})"));
    Ok(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::FakeHl;

    #[test]
    fn the_amounts_in_cents_and_the_kinds() {
        assert_eq!((amount(12.5), amount(3.0), amount(7.019), amount(0.1 + 0.2)), ("12.5".into(), "3".into(), "7.01".into(), "0.3".into()));
        assert!(on_sub("squeeze_short") && on_sub("breakout_short") && !on_sub("squeeze") && !on_sub("breakout") && !on_sub("rsidip"));
    }

    #[test]
    fn it_keeps_twice_the_risk_of_every_short_there() {
        crate::trades::register("SBH", "squeeze_short", 10.0, -1.0);
        crate::trades::register("SBI", "breakout_short", 4.0, -1.0);
        crate::trades::register("SBJ", "rsidip", 50.0, 1.0);
        assert_eq!(held(), 28.0, "the two shorts', not the live account's long");
        for (c, k) in [("SBH", "squeeze_short"), ("SBI", "breakout_short"), ("SBJ", "rsidip")] {
            crate::trades::unregister(c, k);
        }
        assert_eq!(held(), 0.0);
    }

    #[tokio::test]
    async fn a_shortfall_is_sent_over_and_the_surplus_back() {
        let f = FakeHl::start(&[("SBA", 2, 10, 100.0)]).await;
        f.with(|s| s.account_value = Some(40.0));
        let v = venue(&f.venue()).unwrap();
        assert_eq!(v.account, SHORT_ACCOUNT);
        let m = Mover::for_test(&f.base, "0x00000000000000000000000000000000000000aa");
        // enough free: nothing sent
        fund(&v, Some(&m), 30.0).await.unwrap();
        assert!(f.with(|s| s.actions.is_empty()));
        assert_eq!(equity(), 40.0);
        // short: the gap and 5% more, from the main's spot to the sub-account's perps
        fund(&v, Some(&m), 100.0).await.unwrap();
        let a = f.with(|s| s.actions.pop().unwrap());
        assert_eq!((a["type"].as_str(), a["destination"].as_str(), a["sourceDex"].as_str(), a["destinationDex"].as_str(), a["amount"].as_str(), a["fromSubAccount"].as_str()),
            (Some("sendAsset"), Some(SHORT_ACCOUNT), Some("spot"), Some(""), Some("63"), Some("")));
        assert_eq!(f.with(|s| s.account_value), Some(103.0));
        assert_eq!(equity(), 103.0);
        // without the key: short, the trade is skipped (the error told)
        let e = fund(&v, None, 500.0).await.unwrap_err();
        assert!(format!("{e:#}").contains("MAIN_KEY"), "{e:#}");
        // the surplus over `keep` back, from the sub-account to the main's spot; under $5 not moved
        assert_eq!(sweep(&v, Some(&m), 20.0).await.unwrap(), 83.0);
        let a = f.with(|s| s.actions.pop().unwrap());
        assert_eq!((a["destination"].as_str(), a["sourceDex"].as_str(), a["destinationDex"].as_str(), a["amount"].as_str(), a["fromSubAccount"].as_str()),
            (Some("0x00000000000000000000000000000000000000aa"), Some(""), Some("spot"), Some("83"), Some(SHORT_ACCOUNT)));
        assert_eq!(equity(), 20.0);
        assert_eq!(sweep(&v, Some(&m), 16.0).await.unwrap(), 0.0);
        assert_eq!(sweep(&v, None, 0.0).await.unwrap(), 0.0, "no key: nothing moves");
        // a refused move: an error, the equity unchanged
        f.with(|s| s.refuse_sends = true);
        assert!(fund(&v, Some(&m), 500.0).await.is_err());
        assert_eq!(equity(), 20.0);
    }

    #[tokio::test]
    async fn a_unified_sub_account_counts_its_spot_usdc() {
        // 2026-12-03: the perps' value $70 (the margin), the spot's USDC $637 of it $68 held
        let f = FakeHl::start(&[("SBC", 2, 10, 100.0)]).await;
        f.with(|s| {
            s.account_value = Some(70.0);
            s.spot_usdc = Some((637.0, 68.0));
        });
        let v = venue(&f.venue()).unwrap();
        let m = Mover::for_test(&f.base, "0x00000000000000000000000000000000000000aa");
        assert!(unified(&v).await);
        fund(&v, Some(&m), 300.0).await.unwrap();
        assert!(f.with(|s| s.actions.is_empty()), "$569 free there: nothing sent");
        assert_eq!(equity(), 637.0, "the spot's USDC");
        assert_eq!(sweep(&v, Some(&m), 50.0).await.unwrap(), 519.0);
        let a = f.with(|s| s.actions.pop().unwrap());
        assert_eq!((a["sourceDex"].as_str(), a["destinationDex"].as_str(), a["amount"].as_str()), (Some("spot"), Some("spot"), Some("519")));
    }

    #[tokio::test]
    async fn the_open_profit_is_not_swept_out() {
        // 2026-12-05: a short in profit, its resting stop far above the mark; the registry empty (a restart)
        let f = FakeHl::start(&[("SBD", 2, 10, 100.0)]).await;
        f.with(|s| {
            s.account_value = Some(5000.0);
            s.spot_usdc = Some((400.0, 80.0));
            s.positions.insert("SBD".into(), (-10.0, 100.0));
            s.mids.insert("SBD".into(), 80.0);
            s.orders.insert(7, crate::testkit::Order { oid: 7, coin: "SBD".into(), buy: true, px: 110.0, orig: 10.0, left: 10.0,
                reduce: true, trigger: Some(110.0), status: "open".into() });
        });
        let v = venue(&f.venue()).unwrap();
        let m = Mover::for_test(&f.base, "0x00000000000000000000000000000000000000aa");
        // $320 free, $300 to the stop from the mark, $20 a new trade's room: nothing out
        assert_eq!(sweep(&v, Some(&m), 20.0).await.unwrap(), 0.0);
        assert!(f.with(|s| s.actions.is_empty()));
        // the mark at 105: $50 to the stop, $250 out
        f.with(|s| { s.mids.insert("SBD".into(), 105.0); });
        assert_eq!(sweep(&v, Some(&m), 20.0).await.unwrap(), 250.0);
        // no resting stop: 30% of the $1050 notional held
        f.with(|s| { s.orders.clear(); s.spot_usdc = Some((800.0, 80.0)); });
        assert_eq!(sweep(&v, Some(&m), 20.0).await.unwrap(), 385.0);
    }

    #[tokio::test]
    async fn a_new_short_is_not_funded_by_the_open_profit() {
        // $320 free of it $300 the open short's way to its stop: a new trade needing $100 gets $84 (80 x 1.05) sent
        let f = FakeHl::start(&[("SBE", 2, 10, 100.0)]).await;
        f.with(|s| {
            s.spot_usdc = Some((400.0, 80.0));
            s.positions.insert("SBE".into(), (-10.0, 100.0));
            s.mids.insert("SBE".into(), 80.0);
            s.orders.insert(7, crate::testkit::Order { oid: 7, coin: "SBE".into(), buy: true, px: 110.0, orig: 10.0, left: 10.0,
                reduce: true, trigger: Some(110.0), status: "open".into() });
        });
        let v = venue(&f.venue()).unwrap();
        let m = Mover::for_test(&f.base, "0x00000000000000000000000000000000000000aa");
        fund(&v, Some(&m), 100.0).await.unwrap();
        let a = f.with(|s| s.actions.pop().unwrap());
        assert_eq!(a["amount"].as_str(), Some("84"));
        assert_eq!(equity(), 484.0, "the value: the spot's USDC, the move added");
    }

    #[tokio::test]
    async fn the_orders_go_for_the_sub_account() {
        let f = FakeHl::start(&[("SBB", 2, 10, 100.0)]).await;
        let v = venue(&f.venue()).unwrap();
        v.market("SBB", -1.0, false).await.unwrap();
        let body = f.with(|s| s.bodies.last().cloned().unwrap());
        assert_eq!(body["vaultAddress"].as_str(), Some(SHORT_ACCOUNT), "{body}");
        // the live venue's: none
        f.venue().market("SBB", 1.0, false).await.unwrap();
        assert!(f.with(|s| s.bodies.last().unwrap()["vaultAddress"].is_null()));
    }
}
