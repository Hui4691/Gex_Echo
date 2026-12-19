//! Pure routing rules shared by local and board tasks.
use serde_json::{Value, json};
pub mod portfolio;
pub mod routing;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Work,
    Plan,
    Review,
}

impl Phase {
    pub fn for_state(state: &str) -> Option<Self> {
        match state {
            "WORK" => Some(Self::Work),
            "PLAN" => Some(Self::Plan),
            "REVIEW" => Some(Self::Review),
            _ => None,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Work => "W",
            Self::Plan => "R1",
            Self::Review => "R2",
        }
    }
    /// This is the only projection of the current draft visible to a model.
    pub fn view(self, body: &Value) -> Value {
        let mut view = json!({"input":body["input"],"parents":body["parents"]});
        match self {
            Self::Work if !body["feedback"].is_null() => {
                view["feedback"] = body["feedback"].clone()
            }
            Self::Review => {
                view["plan"] = body["R1"]["plan"].clone();
                view["candidate"] = body["W"]["candidate"].clone();
                view["proposed_changes"] = body["W"]["changes"].clone();
            }
            _ => {}
        }
        view
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Reviews {
    Final = 1,
    Pairs = 2,
    Each = 4,
}

impl Reviews {
    pub fn count(self) -> u8 {
        self as u8
    }
    pub fn from_count(n: u64) -> Option<Self> {
        match n {
            1 => Some(Self::Final),
            2 => Some(Self::Pairs),
            4 => Some(Self::Each),
            _ => None,
        }
    }
    pub fn stops_at(self, gate: u8) -> bool {
        (1..=4).contains(&gate) && gate.is_multiple_of(4 / self.count())
    }
    fn risk(value: &Value) -> Self {
        if let Some(items) = value.as_array() {
            return items.iter().map(Self::opinion).max().unwrap_or(Self::Each);
        }
        Self::opinion(value)
    }
    fn opinion(value: &Value) -> Self {
        if ["object", "behavior", "impact", "reason"]
            .iter()
            .all(|k| value[k].as_str().is_some_and(|v| !v.trim().is_empty()))
        {
            value["count"]
                .as_u64()
                .and_then(Self::from_count)
                .unwrap_or(Self::Each)
        } else {
            Self::Each
        }
    }
    /// Missing mandatory opinions are conservative. A later gate can only raise the floor.
    pub fn required(self, gate: u8, body: &Value) -> Self {
        if gate == 1 && body["W"]["disposition"] != "proceed" {
            return Self::Each;
        }
        let mut result = self
            .max(Self::risk(&body["W"]["risk"]))
            .max(Self::risk(&body["R1"]["risk"]));
        if !body["R2"]["risk"].is_null() {
            result = result.max(Self::risk(&body["R2"]["risk"]));
        }
        result
    }
}

/// The reviewer determines their own recommendation before seeing the worker's choice.
pub fn rework_reason(phase: Phase, body: &Value, answer: &Value) -> Option<&'static str> {
    if answer["verdict"] != "PASS" {
        return None;
    }
    let valid = matches!(
        answer["disposition"].as_str(),
        Some("proceed" | "defer" | "stop")
    );
    match phase {
        Phase::Work if !valid => Some("请明确本期整体建议为实施、暂缓或不做。"),
        Phase::Review if !valid || answer["disposition"] != body["W"]["disposition"] => {
            Some("本期整体建议未通过独立核对。请核实范围、判断依据和实施、暂缓或不做的结论。")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn risk_never_lowers_the_floor() {
        let low =
            json!({"count":1,"object":"order","behavior":"book","impact":"time","reason":"local"});
        let mut body = json!({"W":{"disposition":"proceed","risk":low},"R1":{"risk":low}});
        assert_eq!(Reviews::Pairs.required(1, &body), Reviews::Pairs);
        body["R1"]["risk"]["reason"] = json!(" ");
        assert_eq!(Reviews::Final.required(1, &body), Reviews::Each);
        assert_eq!(Reviews::from_count(3), None);
        assert_eq!(Reviews::risk(&json!([low, low])), Reviews::Final);
        assert_eq!(Reviews::risk(&json!([low, {}])), Reviews::Each);
        assert_eq!(Reviews::risk(&json!([])), Reviews::Each);
    }
    #[test]
    fn projections_do_not_disclose_the_draft_to_the_planner() {
        let body = json!({"input":"a","parents":[],"feedback":"old","W":{"disposition":"stop","candidate":"b","changes":{}},"R1":{"plan":"p"}});
        assert_eq!(Phase::Plan.view(&body), json!({"input":"a","parents":[]}));
        assert_eq!(
            Phase::Review.view(&body),
            json!({"input":"a","parents":[],"candidate":"b","plan":"p","proposed_changes":{}})
        );
        assert_eq!(Phase::Work.view(&body)["feedback"], "old");
    }
}
