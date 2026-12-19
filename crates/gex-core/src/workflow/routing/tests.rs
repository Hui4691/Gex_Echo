use super::*;
fn local() -> Value {
    let r = json!({"object":"export","behavior":"wording","impact":"message","reason":"display only","count":1,"track":"local","boundary":"one popup","rollback":"restore text"});
    json!({"fast_basis":{"task":"T1","generation":1,"source":"source","trace":"worker","originals":{"Q1":digest(&json!("approved")).unwrap()}},"W":{"verdict":"PASS","disposition":"proceed","changes":{},"risk":r},"entries":{"Q1":"approved"},"R1":{"verdict":"PASS","risk":r,"plan":plan(true)},"R2":{"verdict":"PASS","disposition":"proceed"}})
}
fn plan(first: bool) -> Value {
    let mut q = json!([{"id":"A","source":"Q1","step":"export outside org","expected":"denied"}]);
    if first {
        q[0]["counterexample"] = json!("tenant data disclosed");
    }
    q
}
fn prepare(f: &mut FastLab, q: &mut Value) {
    if f.state() == State::F2Plan {
        f.freeze_plan(&f.version.clone(), &plan(false)).unwrap();
    }
    f.freeze_draft(&f.version.clone(), &q["draft"]).unwrap();
    q["review"]["plan"] = f.review_basis().unwrap()["binding"].clone();
}
fn pass(f: &mut FastLab, first: bool) {
    let mut q = packet(first);
    prepare(f, &mut q);
    f.submit(&f.version.clone(), &q).unwrap();
}
fn packet(first: bool) -> Value {
    let mut w = if first {
        json!({"current":"failed","goal":"show retry","change":"message","boundary":"popup","risk":"local","rollback":"restore"})
    } else {
        json!({"before":"failed","after":"try again","design":"replace label","verification":"fail export","adjacent":"success","prd":"delta","delivery":"message"})
    };
    w["impact"] = json!("local");
    w["evidence"] = json!(["Q1"]);
    json!({"draft":w,"review":{"reason":"same scope","verdict":"PASS","impact":"local","draft":digest(&w).unwrap(),"observations":[{"id":"A","actual":"denied"}]}})
}
#[test]
fn export_wording_and_tenant_scope() {
    for policy in [Policy::FinalOnly, Policy::Both] {
        let mut f = FastLab::open(&local(), policy, Reviews::Each).unwrap();
        let stale = f.version.clone();
        pass(&mut f, true);
        assert_eq!(f.owner(&stale, "x"), Err("STALE"));
        if policy == Policy::Both {
            f.owner(&f.version.clone(), "range").unwrap();
        }
        let mut correct = packet(false);
        prepare(&mut f, &mut correct);
        assert_eq!(f.state(), State::F2Review);
        let mut wrong = correct.clone();
        wrong["draft"]["design"] = json!("export other org");
        assert_eq!(f.submit(&f.version.clone(), &wrong), Err("UNBOUND_REVIEW"));
        f.submit(&f.version.clone(), &correct).unwrap();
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
        pass(&mut f, true);
        let mut q = packet(false);
        q["review"]["impact"] = json!(impact);
        q["approved_g1"] = json!(f.history[0]["previous"]);
        prepare(&mut f, &mut q);
        f.submit(&f.version.clone(), &q).unwrap();
        assert_eq!(f.state(), State::Standard(1));
        assert_eq!(f.history[4]["body"], q);
        assert_eq!(f.history()[4]["escalation"], "NON_LOCAL_IMPACT");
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
            pass(&mut f, true);
        }
        let mut bad = packet(first);
        bad["draft"]["evidence"] = json!([]);
        bad["review"]["draft"] = json!(digest(&bad["draft"]).unwrap());
        prepare(&mut f, &mut bad);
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
    prepare(&mut f, &mut q);
    let start = f.pin().to_owned();
    assert_eq!(f.submit(&start, &q), Err("UNBOUND_REVIEW"));
    assert_eq!(f.history().len(), 1);
    q["review"]["draft"] = json!(digest(&q["draft"]).unwrap());
    f.submit(&start, &q).unwrap();
    assert_eq!(f.history()[1]["escalation"], "REVIEW_VETO");
    assert_eq!(f.state(), State::Standard(1));
    assert_eq!(f.submit(&start, &packet(true)), Err("STALE"));
}

#[test]
fn stale_evidence_binding() {
    for evidence in [json!(["Q2"]), json!(["Q1", "Q1"])] {
        let mut f = FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
        let mut q = packet(true);
        assert_eq!(q["draft"]["evidence"], json!(["Q1"]));
        q["draft"]["evidence"] = evidence;
        q["review"]["draft"] = json!(digest(&q["draft"]).unwrap());
        prepare(&mut f, &mut q);
        let old_pin = f.pin().to_owned();
        f.submit(&old_pin, &q).unwrap();
        assert_eq!(f.state(), State::Standard(1));
        assert_eq!(f.submit(&old_pin, &q), Err("STALE"));
        let pin = f.pin().to_owned();
        assert_eq!(f.submit(&pin, &packet(true)), Err("STALE"));
        assert_eq!(f.history()[1]["body"], q);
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
        pass(&mut f, first);
        f.owner(&f.version.clone(), if first { "range" } else { "final" })
            .unwrap();
    }
    assert_eq!(
        new().restore(f.history(), f.pin()).unwrap().state(),
        State::Delivered
    );
    assert!(new().restore(&f.history()[..3], f.pin()).is_err());
    let mut edited = f.history().to_vec();
    edited[6]["body"]["simulation_owner_receipt"] = json!("substitute");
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
    pass(&mut f, true);
    f.owner(&f.version.clone(), "range").unwrap();
    let mut change = packet(false);
    change["draft"]["scope_changed"] = json!(true);
    change.as_object_mut().unwrap().remove("review");
    f.freeze_plan(&f.version.clone(), &plan(false)).unwrap();
    f.freeze_draft(&f.version.clone(), &change["draft"])
        .unwrap();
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
        if role == "draft" {
            assert_eq!(
                f.freeze_draft(&f.version.clone(), &q["draft"]),
                Err("INVALID_SCOPE")
            );
            assert_eq!(f.state(), State::F1);
            assert!(f.history().is_empty());
        } else {
            prepare(&mut f, &mut q);
            assert_eq!(f.submit(&f.version.clone(), &q), Err("UNBOUND_REVIEW"));
            assert_eq!(f.state(), State::F1Review);
            assert_eq!(f.history().len(), 1);
        }
    }
}

#[test]
fn owner_receipt_reuse_is_stale_and_new_id_delivers() {
    let mut f = FastLab::open(&local(), Policy::Both, Reviews::Final).unwrap();

    pass(&mut f, true);

    let pin = f.pin().to_owned();
    assert_eq!(f.owner(&pin, "x"), Ok(()));

    pass(&mut f, false);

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

    let mut stale = packet(true);
    prepare(&mut f, &mut stale);
    let pin = f.pin().to_owned();
    stale["review"]["draft"] = json!("wrong");
    stale["review"]["scope_changed"] = json!(true);
    assert_eq!(f.submit(&pin, &stale), Err("UNBOUND_REVIEW"));
    assert_eq!(f.history().len(), 1);

    let pin = f.pin().to_owned();
    let mut valid = packet(true);
    valid["review"]["plan"] = stale["review"]["plan"].clone();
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
    prepare(&mut f, &mut first);
    f.submit(&f.version.clone(), &first).unwrap();
    f.owner(&f.version.clone(), "real").unwrap();
    pass(&mut f, false);
    f.owner(&f.version.clone(), "final").unwrap();
    let mut history = f.history().to_vec();
    history[6]["body"]["simulation_owner_receipt"] = json!("real");
    let head = digest(&history[6]).unwrap();
    assert!(matches!(new().restore(&history, &head), Err("STALE")));
}

#[test]
fn missing_independent_plan_blocks_shadow() {
    let mut body = local();
    body["R1"].as_object_mut().unwrap().remove("plan");
    assert!(FastLab::open(&body, Policy::FinalOnly, Reviews::Final).is_err());
}
#[test]
fn combined_packet_cannot_introduce_its_own_plan() {
    let mut f = FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
    let mut q = packet(true);
    q["review"]["plan"] = json!("invented after seeing the draft");
    assert!(f.submit(&f.version.clone(), &q).is_err());
    assert!(f.history().is_empty());
}

#[test]
fn isolated_f2_plan_survives_restart_and_cannot_be_replaced() {
    let new = || FastLab::open(&local(), Policy::FinalOnly, Reviews::Final).unwrap();
    let mut f = new();
    let mut first = packet(true);
    first["draft"]["private_notes"] = json!("must not project");
    first["review"]["draft"] = json!(digest(&first["draft"]).unwrap());
    prepare(&mut f, &mut first);
    f.submit(&f.version.clone(), &first).unwrap();
    let previous = f.pin().to_owned();
    let basis = f.planning_basis().unwrap();
    assert_eq!(basis["entries"], local()["entries"]);
    assert_eq!(basis["scope"]["goal"], "show retry");
    assert!(basis["scope"].get("private_notes").is_none());
    assert!(basis.get("review").is_none());
    assert!(f.review_basis().is_err());
    let mut next = packet(false);
    assert!(f.freeze_draft(&previous, &next["draft"]).is_err());
    let mut wrong = plan(false);
    wrong[0]["source"] = json!("unread");
    assert!(f.freeze_plan(&previous, &wrong).is_err());
    f.freeze_plan(&previous, &plan(false)).unwrap();
    assert!(f.freeze_plan(&f.version.clone(), &plan(false)).is_err());
    let mut f = new().restore(f.history(), f.pin()).unwrap();
    f.freeze_draft(&f.version.clone(), &next["draft"]).unwrap();
    let mut f = new().restore(f.history(), f.pin()).unwrap();
    assert!(f.planning_basis().is_err());
    assert_eq!(f.review_basis().unwrap()["plan"], plan(false));
    let pin = f.pin().to_owned();
    next["review"]["plan"] = first["review"]["plan"].clone();
    assert_eq!(f.submit(&pin, &next), Err("UNBOUND_REVIEW"));
    next["review"]["plan"] = f.review_basis().unwrap()["binding"].clone();
    for bad in [
        json!([]),
        json!([{"id":"A","actual":" "}]),
        json!([{"id":"other","actual":"ok"}]),
    ] {
        let mut stale = next.clone();
        stale["review"]["observations"] = bad;
        assert_eq!(f.submit(&pin, &stale), Err("UNBOUND_REVIEW"));
        assert_eq!(f.pin(), pin);
    }
    let mut changed = next.clone();
    changed["draft"]["design"] = json!("different");
    changed["review"]["draft"] = json!(digest(&changed["draft"]).unwrap());
    assert_eq!(f.submit(&pin, &changed), Err("UNBOUND_REVIEW"));
    f.submit(&pin, &next).unwrap();
    assert_eq!(f.state(), State::F2Confirmation);
}

#[test]
fn inherit_only_a_checked_local_review_without_requiring_a_second_route_vote() {
    let mut body = inherited_body();
    let project = |v: &Value| FastLab::from_reviewed(v, Policy::FinalOnly, Reviews::Each);
    let trial = project(&body).unwrap();
    assert_eq!(trial.state(), State::F2Plan);
    let basis = trial.planning_basis().unwrap();
    assert_eq!(basis["scope"]["goal"], "clarity");
    assert_eq!(basis["scope"]["evidence"], json!(["Q1"]));
    assert!(basis.get("observations").is_none());
    for (key, value) in [
        ("track", json!("sensitive")),
        ("count", json!(2)),
        ("reason", json!("")),
    ] {
        let mut invalid = body.clone();
        invalid["R2"]["risk"][key] = value;
        assert!(project(&invalid).is_err());
    }
    body["R2"]["observations"][0]["id"] = json!("another");
    assert!(matches!(project(&body), Err("UNBOUND_REVIEW")));
}

fn inherited_body() -> Value {
    let mut b = local();
    b["W"]["evidence"] = json!("worker");
    b["R2"]["evidence"] = json!("review");
    b["R2"]["observations"] = json!([{"id":"A","actual":"denied"}]);
    b["R2"]["analysis"] = json!({"current":"failure","need":"clarity","direction":"retry","feasibility":"reuse the message key","process":"export and retry"});
    b["R2"]["risk"] = json!({"object":"export","behavior":"wording","impact":"message","reason":"display only","count":1});
    b["fast_basis"]["reviewed"] = json!({
        "rules":[{"id":"B1","source":"Q1","behavior":"same tenant","test":"deny other tenant"},
                 {"id":"B2","source":"Q1","behavior":"retry failed only","test":"skip successes"}],
        "clarifications":[{"question":"retry how?","answer":"failed only"}],
        "decisions":{"project":{"tenant":"current"},"task":{}}
    });
    b
}

#[test]
fn inherited_plan_needs_every_rule_even_if_both_use_one_source() {
    let mut b = inherited_body();
    b["R1"]["plan"][0]["step"] = json!("PRIVATE_PLAN");
    b["R2"]["report"] = json!("PRIVATE_REPORT");
    let start = || FastLab::from_reviewed(&b, Policy::FinalOnly, Reviews::Each).unwrap();
    let mut f = start();
    let pin = f.pin().to_owned();
    assert_eq!(
        f.freeze_plan(&pin, &plan(false)),
        Err("INCOMPLETE_UPSTREAM")
    );
    let basis = f.planning_basis().unwrap();
    let scope = &basis["scope"];
    assert_eq!(scope["rules"], b["fast_basis"]["reviewed"]["rules"]);
    assert_eq!(scope["clarifications"][0]["answer"], "failed only");
    assert_eq!(scope["decisions"]["project"]["tenant"], "current");
    assert_eq!(scope["feasibility"], "reuse the message key");
    assert!(!basis.to_string().contains("PRIVATE_"));
    let mut p = plan(false);
    p[0]["covers"] = json!(["G1/B1"]);
    assert_eq!(f.freeze_plan(&pin, &p), Err("INCOMPLETE_UPSTREAM"));
    p[0]["covers"] = json!(["G1/B1", "G1/B9"]);
    assert_eq!(f.freeze_plan(&pin, &p), Err("BAD_UPSTREAM"));
    p[0]["covers"] = json!(["G1/B1", "G1/B2"]);
    f.freeze_plan(&pin, &p).unwrap();
    let mut saved = f.history().to_vec();
    assert_eq!(start().restore(&saved, f.pin()).unwrap().state(), State::F2);
    saved[0]["body"]["goal"] = json!("different");
    assert!(start().restore(&saved, f.pin()).is_err());
}

#[test]
fn f2_may_not_claim_a_read_from_a_worker_only_g1_window() {
    let mut b = inherited_body();
    b["fast_basis"]["originals"]["private_g1"] = json!(digest(&json!("internal")).unwrap());
    let start = || FastLab::from_reviewed(&b, Policy::FinalOnly, Reviews::Final).unwrap();
    let mut trial = start();
    assert!(
        !trial
            .planning_basis()
            .unwrap()
            .to_string()
            .contains("private_g1")
    );
    let mut p = plan(false);
    p[0]["covers"] = json!(["G1/B1", "G1/B2"]);
    trial.freeze_plan(&trial.version.clone(), &p).unwrap();
    let mut q = packet(false);
    q["draft"]["evidence"] = json!(["private_g1"]);
    q["review"]["draft"] = json!(digest(&q["draft"]).unwrap());
    trial
        .freeze_draft(&trial.version.clone(), &q["draft"])
        .unwrap();
    assert_eq!(trial.state(), State::Standard(1));
    assert_eq!(trial.history()[3]["escalation"], "NO_EVIDENCE");
    assert_eq!(trial.submit(&trial.version.clone(), &q), Err("STALE"));
    assert_eq!(
        start()
            .restore(trial.history(), trial.pin())
            .unwrap()
            .state(),
        State::Standard(1)
    );
}

#[test]
fn signed_scope_change_invalidates_inherited_history_and_two_stop_still_waits() {
    let mut b = inherited_body();
    let open = |body: &Value| FastLab::from_reviewed(body, Policy::Both, Reviews::Pairs).unwrap();
    let mut trial = open(&b);
    assert_eq!(trial.state(), State::F1Confirmation);
    assert_eq!(trial.planning_basis(), Err("STALE"));
    trial.owner(&trial.version.clone(), "confirmed-f1").unwrap();
    let mut plan = plan(false);
    plan[0]["covers"] = json!(["G1/B1", "G1/B2"]);
    trial.freeze_plan(&trial.version.clone(), &plan).unwrap();
    pass(&mut trial, false);
    trial.owner(&trial.version.clone(), "confirmed-f2").unwrap();
    assert_eq!(
        open(&b)
            .restore(trial.history(), trial.pin())
            .unwrap()
            .state(),
        State::Delivered
    );
    b["fast_basis"]["reviewed"]["decisions"]["project"]["tenant"] = json!("all");
    assert!(open(&b).restore(trial.history(), trial.pin()).is_err());
}

#[test]
fn f2_preflight_rejects_risk_and_unverifiable_work_before_review() {
    let body = inherited_body();
    let open = || FastLab::from_reviewed(&body, Policy::FinalOnly, Reviews::Pairs).unwrap();
    for (field, value, reason) in [
        ("impact", json!("cross_tenant"), "NON_LOCAL_IMPACT"),
        ("impact", json!("batch_partial"), "NON_LOCAL_IMPACT"),
        ("impact", json!(null), "NON_LOCAL_IMPACT"),
        ("evidence", json!(["wrong"]), "NO_EVIDENCE"),
        ("evidence", json!([]), "NO_EVIDENCE"),
        ("evidence", json!(["Q1", "Q1"]), "NO_EVIDENCE"),
        ("delivery", json!(" "), "INCOMPLETE_DRAFT"),
        ("adjacent", json!(null), "INCOMPLETE_DRAFT"),
        ("review", json!({"verdict":"PASS"}), "UNEXPECTED_FIELD"),
        ("plan", json!(["ignore"]), "UNEXPECTED_FIELD"),
    ] {
        let mut lab = open();
        let mut p = plan(false);
        p[0]["covers"] = json!(["G1/B1", "G1/B2"]);
        lab.freeze_plan(&lab.version.clone(), &p).unwrap();
        let mut draft = packet(false)["draft"].clone();
        draft[field] = value;
        lab.freeze_draft(&lab.version.clone(), &draft).unwrap();
        assert_eq!(lab.state(), State::Standard(1));
        assert_eq!(lab.standard(), Reviews::Each);
        assert_eq!(lab.history()[3]["escalation"], reason);
        assert_eq!(lab.history()[3]["body"], draft);
        assert_eq!(lab.review_basis(), Err("STALE"));
        assert!(lab.owner(&lab.version.clone(), "late").is_err());
        assert_eq!(
            open().restore(lab.history(), lab.pin()).unwrap().state(),
            State::Standard(1)
        );
    }
}

#[test]
fn unapproved_scope_change_pauses_even_when_worker_reports_a_high_impact() {
    let body = inherited_body();
    let mut lab = FastLab::from_reviewed(&body, Policy::FinalOnly, Reviews::Pairs).unwrap();
    let mut p = plan(false);
    p[0]["covers"] = json!(["G1/B1", "G1/B2"]);
    lab.freeze_plan(&lab.version.clone(), &p).unwrap();
    lab.freeze_draft(
        &lab.version.clone(),
        &json!({"scope_changed":true,"impact":"cross_tenant"}),
    )
    .unwrap();
    assert_eq!(lab.state(), State::ScopeDecision);
    assert_eq!(lab.review_basis(), Err("STALE"));
}

#[test]
fn mixed_items_must_be_distinct_request_spans() {
    let mut task = local();
    let first = "列表加筛选";
    let second = "修正导出报错";
    for role in ["W", "R1"] {
        task[role]["risk"]["track"] = json!("mixed");
    }
    for (request, items) in [
        ("列表加筛选", json!([first, "筛选"])),
        ("列表加筛选按钮", json!([first, "筛选按钮"])),
        ("列表加筛选", json!([first, second])),
        (
            "列表加筛选，列表加筛选，修正导出报错",
            json!([first, second]),
        ),
    ] {
        task["entries"] = json!({"row1":request,"attachment":second});
        for role in ["W", "R1"] {
            task[role]["risk"]["items"] = items.clone();
        }
        assert_eq!(
            shadow(&task, Policy::Legacy)["route"]["track"],
            "standard",
            "{request}"
        );
    }
    task["entries"] = json!({"row1":"列表加筛选，修正导出报错"});
    task["W"]["risk"]["items"] = json!([second, first]);
    task["R1"]["risk"]["items"] = json!([first, second]);
    assert_eq!(
        shadow(&task, Policy::Legacy)["route"],
        json!({"track":"separate","items":[first,second],"requires_owner":true})
    );
    task["R2"]["risk"] = json!({"count":4,"track":"sensitive"});
    assert_eq!(shadow(&task, Policy::Legacy)["route"]["track"], "standard");
}

#[test]
fn planning_veto_blocks_draft_and_survives_restore() {
    for policy in [Policy::FinalOnly, Policy::Both] {
        for (stop, expected) in [
            ("sensitive", State::Standard(1)),
            ("missing_evidence", State::Standard(1)),
            ("scope_changed", State::ScopeDecision),
        ] {
            let open = || FastLab::open(&local(), policy, Reviews::Final).unwrap();
            let mut f = open();
            pass(&mut f, true);
            if policy == Policy::Both {
                f.owner(&f.version.clone(), "range").unwrap();
            }
            let pin = f.version.clone();
            let veto = json!({"stop":stop,"reason":"unverified shared view"});
            for invalid in [
                json!({"stop":"other","reason":"x"}),
                json!({"stop":stop,"reason":" "}),
                json!({"stop":stop,"reason":"x","plan":[]}),
            ] {
                assert!(f.freeze_plan(&pin, &invalid).is_err());
                assert_eq!(f.pin(), pin);
            }
            assert_eq!(f.freeze_plan("old", &veto), Err("STALE"));
            f.freeze_plan(&pin, &veto).unwrap();
            assert_eq!(f.state(), expected);
            assert_eq!(f.history().last().unwrap()["body"], veto);
            assert!(
                f.freeze_draft(&f.version.clone(), &packet(false)["draft"])
                    .is_err()
            );
            if expected == State::ScopeDecision {
                f.owner(&f.version.clone(), "scope").unwrap();
            }
            assert_eq!(f.state(), State::Standard(1));
            let restored = open().restore(f.history(), f.pin()).unwrap();
            assert_eq!(restored.state(), f.state());
            assert_eq!(restored.standard(), f.standard());
        }
    }
}
