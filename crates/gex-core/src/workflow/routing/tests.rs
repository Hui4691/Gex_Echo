use super::*;
fn local() -> Value {
    let r = json!({"object":"export","behavior":"wording","impact":"message","reason":"display only","count":1,"track":"local","boundary":"one popup","rollback":"restore text"});
    json!({"fast_basis":{"task":"T1","generation":1,"source":"source","trace":"worker","originals":{"Q1":digest(&json!("approved")).unwrap()}},"W":{"verdict":"PASS","disposition":"proceed","changes":{},"risk":r},"R1":{"verdict":"PASS","risk":r},"R2":{"verdict":"PASS","disposition":"proceed"}})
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

#[test]
fn stale_evidence_binding() {
    for evidence in [json!(["Q2"]), json!(["Q1", "Q1"])] {
        let mut f = FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
        let old_pin = f.pin().to_owned();
        let mut q = packet(true);
        assert_eq!(q["draft"]["evidence"], json!(["Q1"]));
        q["draft"]["evidence"] = evidence;
        q["review"]["draft"] = json!(digest(&q["draft"]).unwrap());
        f.submit(&old_pin, &q).unwrap();
        assert_eq!(f.state(), State::Standard(1));
        assert_eq!(f.submit(&old_pin, &q), Err("STALE"));
        let pin = f.pin().to_owned();
        assert_eq!(f.submit(&pin, &packet(true)), Err("STALE"));
        assert_eq!(f.history()[0]["body"], q);
    }
}

#[test]
fn frozen_inputs_do_not_cross_task_generation_or_confirmation_policy() {
    let open = |body: &Value| FastLab::open(body, Policy::FinalOnly, Reviews::Final);
    let original = open(&local()).unwrap();
    for (key, other) in [
        ("task", json!("T2")),
        ("generation", json!(2)),
        ("source", json!("v2")),
        ("trace", json!("second")),
    ] {
        let mut body = local();
        body["fast_basis"][key] = other;
        let mut changed = open(&body).unwrap();
        assert_eq!(changed.submit(original.pin(), &packet(true)), Err("STALE"));
        assert!(changed.history().is_empty());
    }
    let mut both = FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();
    assert_eq!(both.submit(original.pin(), &packet(true)), Err("STALE"));
    let mut missing = local();
    missing["fast_basis"] = Value::Null;
    assert!(matches!(open(&missing), Err("UNBOUND_SOURCE")));
}

#[test]
fn restore_replays_owner_stops_and_rejects_changed_or_truncated_history() {
    let new = || FastLab::open(&local(), Policy::Both, Reviews::Each).unwrap();
    let mut f = new();
    for first in [true, false] {
        f.submit(&f.version.clone(), &packet(first)).unwrap();
        f.owner(&f.version.clone(), if first { "range" } else { "final" })
            .unwrap();
    }
    assert_eq!(
        new().restore(f.history(), f.pin()).unwrap().state(),
        State::Delivered
    );
    assert!(new().restore(&f.history()[..3], f.pin()).is_err());
    let mut edited = f.history().to_vec();
    edited[3]["body"]["simulation_owner_receipt"] = json!("substitute");
    assert!(new().restore(&edited, f.pin()).is_err());
    let mut edited = f.history().to_vec();
    edited[0]["to"] = json!("Delivered");
    assert!(new().restore(&edited, f.pin()).is_err());
    let mut wrong = local();
    wrong["fast_basis"]["generation"] = json!(2);
    let fresh = FastLab::open(&wrong, Policy::Both, Reviews::Each).unwrap();
    assert!(fresh.restore(f.history(), f.pin()).is_err());
}

#[test]
fn scope_change_after_range_confirmation_requires_fresh_owner_receipt() {
    let new = || FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();
    let mut f = new();
    f.submit(&f.version.clone(), &packet(true)).unwrap();
    f.owner(&f.version.clone(), "range").unwrap();
    let mut change = packet(false);
    change["draft"]["scope_changed"] = json!(true);
    change.as_object_mut().unwrap().remove("review");
    f.submit(&f.version.clone(), &change).unwrap();
    assert_eq!(f.state(), State::ScopeDecision);
    let mut resumed = new().restore(f.history(), f.pin()).unwrap();
    let pin = resumed.pin().to_owned();
    for old in ["range", "  range "] {
        assert_eq!(resumed.owner(&pin, old), Err("STALE"));
        assert_eq!(resumed.pin(), pin);
    }
    resumed.owner(&pin, "scope").unwrap();
    assert_eq!(resumed.state(), State::Standard(1));
    assert_eq!(
        new()
            .restore(resumed.history(), resumed.pin())
            .unwrap()
            .state(),
        State::Standard(1)
    );
}

#[test]
fn invalid_scope_flags_cannot_silently_continue() {
    for role in ["draft", "review"] {
        let mut f = FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();
        let mut q = packet(true);
        q[role]["scope_changed"] = json!("true");
        q["review"]["draft"] = json!(digest(&q["draft"]).unwrap());
        assert!(f.submit(&f.version.clone(), &q).is_err());
        assert_eq!(f.state(), State::F1);
        assert!(f.history().is_empty());
    }
}

#[test]
fn owner_receipt_reuse_is_stale_and_new_id_delivers() {
    let mut f = FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();

    let pin = f.pin().to_owned();
    assert_eq!(f.submit(&pin, &packet(true)), Ok(()));

    let pin = f.pin().to_owned();
    assert_eq!(f.owner(&pin, "x"), Ok(()));

    let pin = f.pin().to_owned();
    assert_eq!(f.submit(&pin, &packet(false)), Ok(()));

    let pin = f.pin().to_owned();
    let state = f.state();
    let history = f.history().to_vec();
    assert_eq!(f.owner(&pin, "x"), Err("STALE"));
    assert_eq!(f.state(), state);
    assert_eq!(f.pin(), pin.as_str());
    assert_eq!(f.history(), history.as_slice());

    let pin = f.pin().to_owned();
    assert_eq!(f.owner(&pin, "y"), Ok(()));
    assert_eq!(f.state(), State::Delivered);
}

#[test]
fn unbound_stale_review_does_not_trigger_scope_decision() {
    let mut f = FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();

    let pin = f.pin().to_owned();
    let mut stale = packet(true);
    stale["review"]["draft"] = json!("wrong");
    stale["review"]["scope_changed"] = json!(true);
    assert_eq!(f.submit(&pin, &stale), Err("UNBOUND_REVIEW"));
    assert_eq!(f.history().len(), 0);

    let pin = f.pin().to_owned();
    let mut valid = packet(true);
    valid["review"]["scope_changed"] = json!(true);
    assert_eq!(f.submit(&pin, &valid), Ok(()));
    assert_eq!(f.state(), State::ScopeDecision);
}

#[test]
fn restore_rejects_replayed_receipt_even_with_matching_event_digest() {
    let new = || FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();
    let mut f = new();
    let mut first = packet(true);
    first["simulation_owner_receipt"] = json!("real");
    f.submit(&f.version.clone(), &first).unwrap();
    f.owner(&f.version.clone(), "real").unwrap();
    f.submit(&f.version.clone(), &packet(false)).unwrap();
    f.owner(&f.version.clone(), "final").unwrap();
    let mut history = f.history().to_vec();
    history[3]["body"]["simulation_owner_receipt"] = json!("real");
    let head = digest(&history[3]).unwrap();
    assert!(matches!(new().restore(&history, &head), Err("STALE")));
}
