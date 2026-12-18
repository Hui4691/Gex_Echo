use super::*;
fn local() -> Value {
    let r = json!({"object":"export","behavior":"wording","impact":"message","reason":"display only","count":1,"track":"local","boundary":"one popup","rollback":"restore text"});
    json!({"W":{"verdict":"PASS","disposition":"proceed","changes":{},"risk":r},"R1":{"verdict":"PASS","risk":r},"R2":{"verdict":"PASS","disposition":"proceed"}})
}
fn packet(first: bool) -> Value {
    let mut w = if first {
        json!({"current":"failed","goal":"show retry","change":"message","boundary":"popup","risk":"local","rollback":"restore"})
    } else {
        json!({"before":"failed","after":"try again","design":"replace label","verification":"fail export","adjacent":"success","prd":"delta","delivery":"message"})
    };
    w["impact"] = json!("local");
    w["evidence"] = json!(["Q1"]);
    json!({"draft":w,"review":{"reason":"same scope","verdict":"PASS","impact":"local","draft":digest(&w).unwrap(),"plan":"outside org","observation":"denied"}})
}
#[test]
fn export_wording_and_tenant_scope() {
    for policy in [Policy::FinalOnly, Policy::Both] {
        let mut f = FastLab::open(&local(), policy, Reviews::Each).unwrap();
        let stale = f.version.clone();
        f.submit(&stale, &packet(true)).unwrap();
        assert_eq!(f.owner(&stale, "x"), Err("STALE"));
        if policy == Policy::Both {
            f.owner(&f.version.clone(), "range").unwrap();
        }
        assert_eq!(f.state(), State::F2);
        let mut wrong = packet(false);
        wrong["draft"]["design"] = json!("export other org");
        assert_eq!(f.submit(&f.version.clone(), &wrong), Err("UNBOUND_REVIEW"));
        f.submit(&f.version.clone(), &packet(false)).unwrap();
        assert_eq!(f.state(), State::F2Confirmation);
        f.owner(&f.version.clone(), "final").unwrap();
        assert_eq!(f.state(), State::Delivered);
        assert_eq!(f.standard(), Reviews::Each);
    }
    for policy in [Policy::RequireAllGates, Policy::Legacy] {
        assert!(FastLab::open(&local(), policy, Reviews::Each).is_err());
    }
    for who in ["W", "R1", "R2"] {
        let mut v = local();
        v[who]["risk"] = json!({"count":4,"track":"sensitive"});
        assert_eq!(shadow(&v, Policy::FinalOnly)["route"]["track"], "standard");
    }
}
#[test]
fn escalation_retains_record_and_cannot_be_reversed() {
    for impact in [
        "access",
        "cross_tenant",
        "batch_partial",
        "shared",
        "unknown",
    ] {
        let mut f = FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
        f.submit(&f.version.clone(), &packet(true)).unwrap();
        let mut q = packet(false);
        q["review"]["impact"] = json!(impact);
        q["approved_g1"] = json!(f.history[0]["previous"]);
        f.submit(&f.version.clone(), &q).unwrap();
        assert_eq!(f.state(), State::Standard(1));
        assert_eq!(f.history[1]["body"], q);
        assert_eq!(f.history()[1]["escalation"], "NON_LOCAL_IMPACT");
        assert_eq!(f.standard(), Reviews::Each);
        assert!(f.submit(&f.version.clone(), &packet(false)).is_err());
    }
}
#[test]
fn mixed_requires_independent_agreement_coupling_waits() {
    let mut a = local();
    a["entries"] = json!({"row1":"add filter and fix export message"});
    for who in ["W", "R1"] {
        a[who]["risk"]["track"] = json!("mixed");
        a[who]["risk"]["items"] = json!(["filter", "message"]);
    }
    assert_eq!(shadow(&a, Policy::Legacy)["route"]["track"], "separate");
    a["R1"]["risk"]["items"] = json!(["filter", "filter"]);
    assert_eq!(shadow(&a, Policy::Legacy)["route"]["track"], "standard");
    a["R1"]["risk"]["track"] = json!("coupled");
    assert_eq!(
        shadow(&a, Policy::Legacy)["route"]["split_after"],
        "approved_G1"
    );
}

#[test]
fn missing_evidence_freezes_the_draft_and_prevents_automatic_downgrade() {
    for first in [true, false] {
        let mut f = FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
        if !first {
            f.submit(&f.version.clone(), &packet(true)).unwrap();
        }
        let mut bad = packet(first);
        bad["draft"]["evidence"] = json!([]);
        bad["review"]["draft"] = json!(digest(&bad["draft"]).unwrap());
        let old = f.version.clone();
        f.submit(&old, &bad).unwrap();
        assert_eq!(f.state(), State::Standard(1));
        assert_eq!(f.standard(), Reviews::Each);
        assert_ne!(old, f.version);
        let frozen = f.history().last().unwrap();
        assert_eq!(frozen["body"], bad);
        assert_eq!(frozen["escalation"], "NO_EVIDENCE");
        assert_eq!(f.submit(&f.version.clone(), &packet(first)), Err("STALE"));
        assert_eq!(f.owner(&f.version.clone(), "ok"), Err("NO_CONFIRMATION"));
    }
}

#[test]
fn veto_must_be_bound_and_cannot_be_replaced_with_an_approval() {
    let mut f = FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
    let mut q = packet(true);
    q["review"]["verdict"] = json!("REVISE");
    q["review"]["draft"] = json!("different");
    let start = f.pin().to_owned();
    assert_eq!(f.submit(&start, &q), Err("UNBOUND_REVIEW"));
    assert!(f.history().is_empty());
    q["review"]["draft"] = json!(digest(&q["draft"]).unwrap());
    f.submit(&start, &q).unwrap();
    assert_eq!(f.history()[0]["escalation"], "REVIEW_VETO");
    assert_eq!(f.state(), State::Standard(1));
    assert_eq!(f.submit(&start, &packet(true)), Err("STALE"));
}
