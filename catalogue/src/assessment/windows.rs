//! Time and evidence filters over merged CDMs, before presentation truncation.
//! The flags are review prompts. They neither estimate nor rank collision probability.
use super::{Approach, Duration, EncounterLayer, EpochAge, Serialize, Time};

#[derive(Debug, Serialize)]
pub struct CdmWindows {
    pub within_6h: EncounterLayer,
    pub within_24h: EncounterLayer,
    pub gaps_24h: EncounterLayer,
    pub without_pc_24h: usize,
    pub unconfirmed_or_old_message_24h: usize,
    pub missing_recent_epoch_24h: usize,
    pub next_gap: Option<CdmGap>,
}
#[derive(Debug, Serialize)]
pub struct CdmGap {
    pub ids: [u32; 2],
    pub tca: Time,
    pub issued: Option<Time>,
    pub pc: Option<f64>,
    pub miss_km: Option<f64>,
    pub message_gap: bool,
    pub recent_epochs: [bool; 2],
}
impl CdmWindows {
    pub(super) fn collect(events: &[Approach], at: Time, age: impl Fn(u32) -> EpochAge) -> Self {
        let mut upcoming: Vec<_> = events
            .iter()
            .filter(|e| e.tca > at && e.tca <= at + Duration::hours(24))
            .collect();
        upcoming.sort_unstable_by_key(|e| (e.tca, e.ids));
        let within_6h = EncounterLayer::collect(
            upcoming
                .iter()
                .take_while(|e| e.tca <= at + Duration::hours(6))
                .map(|e| e.ids),
        );
        let within_24h = EncounterLayer::collect(upcoming.iter().map(|e| e.ids));
        let mut without_pc_24h = 0;
        let mut unconfirmed_or_old_message_24h = 0;
        let mut missing_recent_epoch_24h = 0;
        let mut next_gap = None;
        let gaps_24h = EncounterLayer::collect(upcoming.into_iter().filter_map(|e| {
            let recent_epochs = e.ids.map(|id| age(id) == EpochAge::Recent);
            let message_gap = e.issued.is_none_or(|t| t <= at - Duration::hours(24));
            let epoch_gap = recent_epochs.contains(&false);
            without_pc_24h += usize::from(e.pc.is_none());
            unconfirmed_or_old_message_24h += usize::from(message_gap);
            missing_recent_epoch_24h += usize::from(epoch_gap);
            if e.pc.is_some() && !message_gap && !epoch_gap {
                return None;
            }
            next_gap.get_or_insert(CdmGap {
                ids: e.ids,
                tca: e.tca,
                issued: e.issued,
                pc: e.pc,
                miss_km: e.miss_km,
                message_gap,
                recent_epochs,
            });
            Some(e.ids)
        }));
        Self {
            within_6h,
            within_24h,
            gaps_24h,
            without_pc_24h,
            unconfirmed_or_old_message_24h,
            missing_recent_epoch_24h,
            next_gap,
        }
    }
}
