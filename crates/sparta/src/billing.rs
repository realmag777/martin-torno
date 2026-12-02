//! Pure billing rules: the state of a month, the debt of a member and the
//! decision whether the door must let the member in.
//!
//! Nothing here touches the database or the clock: callers pass the payments
//! and today's date, which keeps every rule unit-testable.

use chrono::{Datelike, Duration, NaiveDate};

/// A calendar month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ym {
    pub year: i32,
    pub month: u32,
}

impl Ym {
    pub fn new(year: i32, month: u32) -> Ym {
        Ym { year, month }
    }

    pub fn of(date: NaiveDate) -> Ym {
        Ym {
            year: date.year(),
            month: date.month(),
        }
    }

    fn index(self) -> i32 {
        self.year * 12 + self.month as i32 - 1
    }

    fn from_index(index: i32) -> Ym {
        Ym {
            year: index.div_euclid(12),
            month: index.rem_euclid(12) as u32 + 1,
        }
    }

    /// The month `n` months later (earlier when negative).
    pub fn add(self, n: i32) -> Ym {
        Ym::from_index(self.index() + n)
    }
}

/// The part of a member card that billing depends on.
#[derive(Debug, Clone)]
pub struct BillingMember {
    pub activo: bool,
    pub acceso_denegado: bool,
    pub f_alta: Option<NaiveDate>,
    pub f_baja: Option<NaiveDate>,
    pub dia_pago: u32,
    /// Expected price of one month, in cents (personal price or fee price).
    pub price_cents: i64,
    /// "Precios personalizados": any amount paid settles the month.
    pub custom_prices: bool,
}

#[derive(Debug, Clone)]
pub struct Rules {
    pub grace_days: u32,
    /// How many months before the current one also block access when unpaid.
    /// 0 = only the current month, exactly as specified.
    pub lookback_months: u32,
    /// Deny access automatically for an unpaid month past its deadline.
    /// When false (the default) only the operator blocks a member, with
    /// "Acceso denegado", and only the operator lifts the block.
    pub auto_block: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonthState {
    /// Before the sign-up date, after the leave date, or no fee to pay.
    NoAplica,
    /// A month that has not started yet and is not paid.
    Futuro,
    Pagado,
    /// Paid less than the price.
    Parcial,
    Pendiente,
}

impl MonthState {
    pub fn as_str(self) -> &'static str {
        match self {
            MonthState::NoAplica => "no_aplica",
            MonthState::Futuro => "futuro",
            MonthState::Pagado => "pagado",
            MonthState::Parcial => "parcial",
            MonthState::Pendiente => "pendiente",
        }
    }

    fn is_owed(self) -> bool {
        matches!(self, MonthState::Parcial | MonthState::Pendiente)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessReason {
    Ok,
    /// "Activo" is cleared.
    Baja,
    /// "Acceso denegado" is ticked.
    Manual,
    /// An unpaid month is past its deadline.
    Impago,
    /// Unpaid, but the deadline has not passed yet.
    Gracia,
}

impl AccessReason {
    pub fn as_str(self) -> &'static str {
        match self {
            AccessReason::Ok => "ok",
            AccessReason::Baja => "baja",
            AccessReason::Manual => "manual",
            AccessReason::Impago => "impago",
            AccessReason::Gracia => "gracia",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessDecision {
    pub allowed: bool,
    pub reason: AccessReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebtItem {
    pub ym: Ym,
    pub owed_cents: i64,
}

/// "Día Pago" is limited to 1..=28 so that it exists in every month.
fn clamp_day(dia_pago: u32) -> u32 {
    dia_pago.clamp(1, 28)
}

/// The day the month's fee is due.
pub fn due_date(ym: Ym, dia_pago: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(ym.year, ym.month, clamp_day(dia_pago))
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(ym.year, ym.month, 1).expect("valid month"))
}

/// The last day on which an unpaid month still does not block access.
pub fn deadline(ym: Ym, dia_pago: u32, grace_days: u32) -> NaiveDate {
    due_date(ym, dia_pago) + Duration::days(grace_days as i64)
}

/// Whether a fee is expected from the member for this month at all.
///
/// A member owes every month from the sign-up date on, however long ago
/// that was. Without a sign-up date nothing before the current month is owed.
fn applicable(member: &BillingMember, ym: Ym, today: NaiveDate) -> bool {
    if member.price_cents <= 0 {
        return false;
    }
    let first = member.f_alta.map(Ym::of).unwrap_or_else(|| Ym::of(today));
    if ym < first {
        return false;
    }
    match member.f_baja {
        Some(baja) => ym <= Ym::of(baja),
        // Inactive without a leave date (imported "bajas"): nothing is owed.
        None => member.activo,
    }
}

/// State of one month given the fee amount paid for it.
pub fn month_state(
    member: &BillingMember,
    ym: Ym,
    paid_cents: i64,
    today: NaiveDate,
) -> MonthState {
    // A recorded payment always shows, even outside the membership period.
    if paid_cents > 0 {
        return if member.custom_prices || paid_cents >= member.price_cents {
            MonthState::Pagado
        } else {
            MonthState::Parcial
        };
    }
    if !applicable(member, ym, today) {
        return MonthState::NoAplica;
    }
    if ym > Ym::of(today) {
        return MonthState::Futuro;
    }
    MonthState::Pendiente
}

/// Decide whether the member may enter today.
///
/// `paid` returns the fee amount paid for a month, in cents.
pub fn access_decision(
    member: &BillingMember,
    rules: &Rules,
    paid: &dyn Fn(Ym) -> i64,
    today: NaiveDate,
) -> AccessDecision {
    if !member.activo {
        return AccessDecision {
            allowed: false,
            reason: AccessReason::Baja,
        };
    }
    if member.acceso_denegado {
        return AccessDecision {
            allowed: false,
            reason: AccessReason::Manual,
        };
    }
    let current = Ym::of(today);
    let mut within_grace = false;
    for back in 0..=rules.lookback_months as i32 {
        let ym = current.add(-back);
        let state = month_state(member, ym, paid(ym), today);
        if !state.is_owed() {
            continue;
        }
        if rules.auto_block && today > deadline(ym, member.dia_pago, rules.grace_days) {
            return AccessDecision {
                allowed: false,
                reason: AccessReason::Impago,
            };
        }
        within_grace = true;
    }
    AccessDecision {
        allowed: true,
        reason: if within_grace {
            AccessReason::Gracia
        } else {
            AccessReason::Ok
        },
    }
}

/// Unpaid months up to today and the amount still owed for each.
/// The current month counts from its due date on.
pub fn debt(
    member: &BillingMember,
    paid: &dyn Fn(Ym) -> i64,
    today: NaiveDate,
) -> Vec<DebtItem> {
    let current = Ym::of(today);
    let mut items = Vec::new();
    let mut ym = member.f_alta.map(Ym::of).unwrap_or(current);
    while ym <= current {
        let paid_cents = paid(ym);
        let state = month_state(member, ym, paid_cents, today);
        let due_reached = ym < current || today >= due_date(ym, member.dia_pago);
        if state.is_owed() && due_reached {
            items.push(DebtItem {
                ym,
                owed_cents: (member.price_cents - paid_cents).max(0),
            });
        }
        ym = ym.add(1);
    }
    items
}

/// "Pago próximo": the current month is unpaid and its due date is at most a
/// week away, or already passed while the deadline has not.
pub fn payment_soon(
    member: &BillingMember,
    rules: &Rules,
    paid: &dyn Fn(Ym) -> i64,
    today: NaiveDate,
) -> bool {
    if !member.activo || member.acceso_denegado {
        return false;
    }
    let current = Ym::of(today);
    let state = month_state(member, current, paid(current), today);
    if !state.is_owed() {
        return false;
    }
    let due = due_date(current, member.dia_pago);
    today >= due - Duration::days(7) && today <= deadline(current, member.dia_pago, rules.grace_days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn member() -> BillingMember {
        BillingMember {
            activo: true,
            acceso_denegado: false,
            f_alta: Some(d(2025, 3, 10)),
            f_baja: None,
            dia_pago: 5,
            price_cents: 3500,
            custom_prices: false,
        }
    }

    fn rules() -> Rules {
        Rules {
            grace_days: 5,
            lookback_months: 0,
            // Most tests below exercise the optional automatic blocking.
            auto_block: true,
        }
    }

    /// The default mode: only the operator blocks and unblocks.
    fn manual_rules() -> Rules {
        Rules { auto_block: false, ..rules() }
    }

    // ---- access: manual blocking (default) ----

    #[test]
    fn unpaid_months_never_block_on_their_own() {
        let m = member();
        let r = manual_rules();
        // Nothing paid since sign-up, long past every deadline: still allowed,
        // only flagged as having a payment pending.
        for day in [d(2026, 11, 1), d(2026, 11, 11), d(2026, 11, 30), d(2027, 3, 15)] {
            assert_eq!(
                decide(&m, &r, &[], day),
                AccessDecision { allowed: true, reason: AccessReason::Gracia },
                "{day}"
            );
        }
        assert_eq!(
            decide(&m, &r, &[(2026, 11, 3500)], d(2026, 11, 20)),
            AccessDecision { allowed: true, reason: AccessReason::Ok }
        );
    }

    #[test]
    fn operator_block_stays_until_the_operator_lifts_it() {
        let mut m = member();
        m.acceso_denegado = true;
        let r = manual_rules();
        // Paying does not lift the block.
        let paid = [(2026, 10, 3500), (2026, 11, 3500), (2026, 12, 3500)];
        for day in [d(2026, 11, 3), d(2026, 12, 1), d(2027, 6, 1)] {
            assert_eq!(
                decide(&m, &r, &paid, day),
                AccessDecision { allowed: false, reason: AccessReason::Manual },
                "{day}"
            );
        }
        // Only clearing "Acceso denegado" does.
        m.acceso_denegado = false;
        assert!(decide(&m, &r, &paid, d(2026, 12, 1)).allowed);
    }

    #[test]
    fn manual_mode_still_denies_members_who_left() {
        let mut m = member();
        m.activo = false;
        assert_eq!(decide(&m, &manual_rules(), &[(2026, 11, 3500)], d(2026, 11, 3)).reason, AccessReason::Baja);
    }

    #[test]
    fn debt_is_still_reported_in_manual_mode() {
        let mut m = member();
        m.f_alta = Some(d(2026, 9, 1));
        let items = debt(&m, &paid_map(&[(2026, 9, 3500)]), d(2026, 11, 18));
        assert_eq!(items.len(), 2);
    }

    fn paid_map(entries: &[(i32, u32, i64)]) -> impl Fn(Ym) -> i64 {
        let map: HashMap<Ym, i64> = entries
            .iter()
            .map(|(y, m, cents)| (Ym::new(*y, *m), *cents))
            .collect();
        move |ym| map.get(&ym).copied().unwrap_or(0)
    }

    fn decide(m: &BillingMember, r: &Rules, entries: &[(i32, u32, i64)], today: NaiveDate) -> AccessDecision {
        access_decision(m, r, &paid_map(entries), today)
    }

    // ---- Ym ----

    #[test]
    fn ym_arithmetic_crosses_years() {
        assert_eq!(Ym::new(2025, 12).add(1), Ym::new(2026, 1));
        assert_eq!(Ym::new(2026, 1).add(-1), Ym::new(2025, 12));
        assert_eq!(Ym::new(2025, 11).add(14), Ym::new(2027, 1));
    }

    // ---- access: boundary dates and grace ----

    #[test]
    fn unpaid_month_is_allowed_up_to_the_deadline_inclusive() {
        // Due on the 5th, 5 days of grace: the 10th is the last allowed day.
        let m = member();
        let r = rules();
        let before_due = decide(&m, &r, &[], d(2026, 11, 1));
        assert_eq!(before_due, AccessDecision { allowed: true, reason: AccessReason::Gracia });
        let on_due = decide(&m, &r, &[], d(2026, 11, 5));
        assert!(on_due.allowed);
        let last_day = decide(&m, &r, &[], d(2026, 11, 10));
        assert_eq!(last_day, AccessDecision { allowed: true, reason: AccessReason::Gracia });
        let first_blocked = decide(&m, &r, &[], d(2026, 11, 11));
        assert_eq!(first_blocked, AccessDecision { allowed: false, reason: AccessReason::Impago });
    }

    #[test]
    fn zero_grace_blocks_the_day_after_the_due_date() {
        let m = member();
        let mut r = rules();
        r.grace_days = 0;
        assert!(decide(&m, &r, &[], d(2026, 11, 5)).allowed);
        assert!(!decide(&m, &r, &[], d(2026, 11, 6)).allowed);
    }

    #[test]
    fn paid_current_month_is_allowed_all_month() {
        let m = member();
        let r = rules();
        let paid = [(2026, 11, 3500)];
        assert_eq!(
            decide(&m, &r, &paid, d(2026, 11, 30)),
            AccessDecision { allowed: true, reason: AccessReason::Ok }
        );
    }

    #[test]
    fn new_month_restarts_the_check() {
        // November unpaid and blocked; on December 1st the December deadline
        // has not passed yet (only the current month is checked by default).
        let m = member();
        let r = rules();
        assert!(!decide(&m, &r, &[], d(2026, 11, 30)).allowed);
        assert!(decide(&m, &r, &[], d(2026, 12, 1)).allowed);
        assert!(!decide(&m, &r, &[], d(2026, 12, 11)).allowed);
    }

    #[test]
    fn lookback_keeps_last_months_debtors_blocked() {
        let m = member();
        let mut r = rules();
        r.lookback_months = 1;
        // November unpaid: still blocked on December 1st.
        assert!(!decide(&m, &r, &[], d(2026, 12, 1)).allowed);
        // Paying November lifts the block; December is within its deadline.
        assert!(decide(&m, &r, &[(2026, 11, 3500)], d(2026, 12, 1)).allowed);
        // A debt two months old is outside a one-month lookback.
        assert!(decide(&m, &r, &[(2026, 11, 3500), (2026, 12, 3500)], d(2026, 12, 20)).allowed);
    }

    #[test]
    fn late_due_day_with_grace_reaching_next_month() {
        // Due on the 28th + 5 days = the 3rd of the next month. With the
        // default rule November is no longer checked in December; a lookback
        // of one month blocks from December 4th.
        let mut m = member();
        m.dia_pago = 28;
        let mut r = rules();
        assert!(decide(&m, &r, &[], d(2026, 11, 30)).allowed);
        assert!(decide(&m, &r, &[], d(2026, 12, 4)).allowed);
        r.lookback_months = 1;
        assert!(decide(&m, &r, &[], d(2026, 12, 3)).allowed);
        assert!(!decide(&m, &r, &[], d(2026, 12, 4)).allowed);
    }

    #[test]
    fn due_day_is_clamped_to_28() {
        assert_eq!(due_date(Ym::new(2026, 2), 31), d(2026, 2, 28));
        assert_eq!(due_date(Ym::new(2026, 2), 0), d(2026, 2, 1));
        assert_eq!(deadline(Ym::new(2026, 2), 28, 5), d(2026, 3, 5));
    }

    #[test]
    fn year_boundary() {
        let m = member();
        let r = rules();
        assert!(!decide(&m, &r, &[], d(2026, 12, 31)).allowed);
        assert!(decide(&m, &r, &[], d(2027, 1, 1)).allowed);
        assert!(decide(&m, &r, &[(2027, 1, 3500)], d(2027, 1, 31)).allowed);
    }

    // ---- access: partial payment ----

    #[test]
    fn partial_payment_blocks_after_the_deadline() {
        let m = member();
        let r = rules();
        let paid = [(2026, 11, 2000)];
        assert_eq!(
            decide(&m, &r, &paid, d(2026, 11, 10)),
            AccessDecision { allowed: true, reason: AccessReason::Gracia }
        );
        assert_eq!(
            decide(&m, &r, &paid, d(2026, 11, 11)),
            AccessDecision { allowed: false, reason: AccessReason::Impago }
        );
    }

    #[test]
    fn exact_and_over_payment_count_as_paid() {
        let m = member();
        let r = rules();
        assert!(decide(&m, &r, &[(2026, 11, 3500)], d(2026, 11, 20)).allowed);
        assert!(decide(&m, &r, &[(2026, 11, 4000)], d(2026, 11, 20)).allowed);
        assert!(!decide(&m, &r, &[(2026, 11, 3499)], d(2026, 11, 20)).allowed);
    }

    #[test]
    fn custom_prices_accept_any_amount() {
        let mut m = member();
        m.custom_prices = true;
        let r = rules();
        assert!(decide(&m, &r, &[(2026, 11, 2000)], d(2026, 11, 20)).allowed);
        assert!(!decide(&m, &r, &[], d(2026, 11, 20)).allowed);
    }

    // ---- access: baja and manual block ----

    #[test]
    fn baja_is_denied_even_when_paid() {
        let mut m = member();
        m.activo = false;
        m.f_baja = Some(d(2026, 11, 2));
        let r = rules();
        assert_eq!(
            decide(&m, &r, &[(2026, 11, 3500)], d(2026, 11, 3)),
            AccessDecision { allowed: false, reason: AccessReason::Baja }
        );
    }

    #[test]
    fn manual_block_is_denied_even_when_paid() {
        let mut m = member();
        m.acceso_denegado = true;
        let r = rules();
        assert_eq!(
            decide(&m, &r, &[(2026, 11, 3500)], d(2026, 11, 3)),
            AccessDecision { allowed: false, reason: AccessReason::Manual }
        );
    }

    #[test]
    fn baja_wins_over_manual_block() {
        let mut m = member();
        m.activo = false;
        m.acceso_denegado = true;
        assert_eq!(decide(&m, &rules(), &[], d(2026, 11, 3)).reason, AccessReason::Baja);
    }

    // ---- access: months that do not apply ----

    #[test]
    fn member_without_fee_is_never_blocked_for_payment() {
        let mut m = member();
        m.price_cents = 0;
        assert_eq!(
            decide(&m, &rules(), &[], d(2026, 11, 25)),
            AccessDecision { allowed: true, reason: AccessReason::Ok }
        );
    }

    #[test]
    fn sign_up_month_is_owed_with_the_normal_deadline() {
        // Signed up on November 20th with due day 5: November applies and is
        // already past its deadline, so it must be paid at sign-up.
        let mut m = member();
        m.f_alta = Some(d(2026, 11, 20));
        let r = rules();
        assert!(!decide(&m, &r, &[], d(2026, 11, 20)).allowed);
        assert!(decide(&m, &r, &[(2026, 11, 3500)], d(2026, 11, 20)).allowed);
    }

    #[test]
    fn without_a_sign_up_date_only_the_current_month_counts() {
        let mut m = member();
        m.f_alta = None;
        let today = d(2026, 11, 18);
        assert_eq!(month_state(&m, Ym::new(2026, 10), 0, today), MonthState::NoAplica);
        assert_eq!(month_state(&m, Ym::new(2026, 11), 0, today), MonthState::Pendiente);
        let items = debt(&m, &paid_map(&[]), today);
        assert_eq!(items.iter().map(|i| i.ym).collect::<Vec<_>>(), vec![Ym::new(2026, 11)]);
    }

    // ---- month states ----

    #[test]
    fn month_states_around_membership_period() {
        let mut m = member();
        m.f_baja = Some(d(2026, 6, 15));
        m.activo = false;
        let today = d(2026, 11, 18);
        let st = |y, mo, paid| month_state(&m, Ym::new(y, mo), paid, today);
        assert_eq!(st(2025, 2, 0), MonthState::NoAplica); // before sign-up
        assert_eq!(st(2025, 3, 0), MonthState::Pendiente); // sign-up month
        assert_eq!(st(2025, 4, 3500), MonthState::Pagado);
        assert_eq!(st(2025, 5, 1000), MonthState::Parcial);
        assert_eq!(st(2026, 6, 0), MonthState::Pendiente); // leave month still applies
        assert_eq!(st(2026, 7, 0), MonthState::NoAplica); // after leaving
        assert_eq!(st(2026, 8, 3500), MonthState::Pagado); // a payment always shows
    }

    #[test]
    fn future_months_are_not_pending() {
        let m = member();
        let today = d(2026, 11, 18);
        assert_eq!(month_state(&m, Ym::new(2026, 12), 0, today), MonthState::Futuro);
        assert_eq!(month_state(&m, Ym::new(2026, 12), 3500, today), MonthState::Pagado);
        assert_eq!(month_state(&m, Ym::new(2026, 11), 0, today), MonthState::Pendiente);
    }

    #[test]
    fn inactive_member_without_leave_date_owes_nothing() {
        let mut m = member();
        m.activo = false;
        m.f_baja = None;
        assert_eq!(
            month_state(&m, Ym::new(2026, 5), 0, d(2026, 11, 18)),
            MonthState::NoAplica
        );
    }

    // ---- debt ----

    #[test]
    fn debt_lists_unpaid_and_partial_months() {
        let mut m = member();
        m.f_alta = Some(d(2026, 8, 1));
        let paid = paid_map(&[(2026, 8, 3500), (2026, 10, 2000)]);
        let items = debt(&m, &paid, d(2026, 11, 18));
        assert_eq!(
            items,
            vec![
                DebtItem { ym: Ym::new(2026, 9), owed_cents: 3500 },
                DebtItem { ym: Ym::new(2026, 10), owed_cents: 1500 },
                DebtItem { ym: Ym::new(2026, 11), owed_cents: 3500 },
            ]
        );
    }

    #[test]
    fn current_month_is_debt_only_from_its_due_date() {
        let mut m = member();
        m.f_alta = Some(d(2026, 11, 1));
        m.dia_pago = 15;
        let none = paid_map(&[]);
        assert!(debt(&m, &none, d(2026, 11, 14)).is_empty());
        assert_eq!(debt(&m, &none, d(2026, 11, 15)).len(), 1);
    }

    #[test]
    fn debt_starts_at_sign_up_however_long_ago_and_stops_at_leave_month() {
        let mut m = member();
        m.f_alta = Some(d(2020, 1, 1));
        m.f_baja = Some(d(2026, 9, 10));
        m.activo = false;
        // Nothing limits how far back the debt goes: 81 months here.
        let items = debt(&m, &paid_map(&[]), d(2026, 11, 18));
        assert_eq!(items.len(), 81);
        assert_eq!(items.first().map(|i| i.ym), Some(Ym::new(2020, 1)));
        assert_eq!(items.last().map(|i| i.ym), Some(Ym::new(2026, 9)));
        // Paid months in between are not owed.
        let items = debt(&m, &paid_map(&[(2020, 1, 3500), (2026, 9, 3500)]), d(2026, 11, 18));
        assert_eq!(items.len(), 79);
    }

    // ---- payment soon ----

    #[test]
    fn payment_soon_window() {
        let mut m = member();
        m.dia_pago = 20;
        let r = rules();
        let none = paid_map(&[]);
        assert!(!payment_soon(&m, &r, &none, d(2026, 11, 12)));
        assert!(payment_soon(&m, &r, &none, d(2026, 11, 13)));
        assert!(payment_soon(&m, &r, &none, d(2026, 11, 25)));
        assert!(!payment_soon(&m, &r, &none, d(2026, 11, 26)));
        let paid = paid_map(&[(2026, 11, 3500)]);
        assert!(!payment_soon(&m, &r, &paid, d(2026, 11, 15)));
    }

}
