use super::Object;

/// Catalogue evidence only. Other radius statistics, diameter, radar and
/// geometric area are not measurements of the mean hard-body radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeanRadius {
    Available { meters: f64, record: usize },
    Missing,
    Placeholder,
    Invalid,
    Quarantined,
}

impl Object {
    /// Classify the selected mean or the reason it was withheld.
    /// When all candidates were rejected, prefer an identity-cleared
    /// measurement issue over a rejected identity.
    pub fn mean_radius(&self) -> MeanRadius {
        let Some(field) = self.fields.get("hbr_mean_m") else {
            return MeanRadius::Missing;
        };
        if let Some(record) = field.selected {
            return match self.value("hbr_mean_m").and_then(|s| s.parse::<f64>().ok()) {
                Some(meters) if meters.is_finite() && meters > 0. => {
                    MeanRadius::Available { meters, record }
                }
                _ => MeanRadius::Invalid,
            };
        }
        let rejected = |reason| field.candidates.iter().any(|c| c.excluded == Some(reason));
        if rejected("invalid_measurement") {
            MeanRadius::Invalid
        } else if rejected("placeholder") {
            MeanRadius::Placeholder
        } else if field.candidates.is_empty() {
            MeanRadius::Missing
        } else {
            MeanRadius::Quarantined
        }
    }
}
