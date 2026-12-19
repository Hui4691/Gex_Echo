use super::*;

fn setup() -> (Value, Value) {
    let rule = json!({"id":"D1","version":"v1","status":"active","applies_to":["produce","lesson"],
        "mapping":{"state":{"from":"published","to":"online","trigger":"publish"}}});
    let goal = json!({"goal":"new edition","scope":"course","direction":"publish","evidence":"E1","acceptance":"usable"});
    let parent = json!({"gate":1,"task":"root","state":"APPROVED","packet":"approved1","decisions":[rule],"coverage":{"produce":goal}});
    let base = json!({"id":"produce","owner":"content","track":"standard","result":"edition","success":"published","independent":true,
        "inherits":[{"id":"D1","version":"v1","digest":pin(&rule).unwrap()}],"requires":[]});
    let mut producer = base.clone();
    producer
        .as_object_mut()
        .unwrap()
        .extend(goal.as_object().unwrap().clone());
    let mut consumer = base;
    consumer["id"] = json!("lesson");
    consumer["result"] = json!("course");
    consumer["requires"] = json!(["produce"]);
    (parent, json!([producer, consumer]))
}
fn choose(p: &Value, c: &Value) -> Value {
    json!({"action":"SPLIT","parent":pin(p).unwrap(),"children":pin(c).unwrap()})
}
fn check(p: &Value, c: &Value) -> Result<Value> {
    split(p, c, &choose(p, c))
}
#[test]
fn child_must_match_every_signed_dimension() {
    let (p, c) = setup();
    let v = check(&p, &c).unwrap();
    assert_eq!(v["waves"], json!([["produce"], ["lesson"]]));
    assert_eq!(v["children"]["produce"]["start"], 2);
    assert_eq!(v["children"]["lesson"]["start"], 1);
    for field in CONDITIONS {
        let mut other = c.clone();
        other[0][field] = Value::Null;
        assert_eq!(
            split(&p, &other, &choose(&p, &c)),
            Err("SPLIT_NOT_CONFIRMED")
        );
        assert_eq!(
            check(&p, &other).unwrap()["children"]["produce"]["check"],
            json!([field])
        );
        other[0][field] = json!("different");
        assert_eq!(check(&p, &other), Err("PARENT_CONFLICT"));
    }
}
#[test]
fn reject_stale_mixed_or_circular_splits() {
    let (mut p, c) = setup();
    for (path, bad, code) in [
        ("/0/requires", json!(["lesson"]), "CYCLE"),
        ("/0/requires", json!(["missing"]), "ORPHAN"),
        ("/1/id", json!("produce"), "DUPLICATE_ID"),
        ("/1/inherits", json!([]), "MISSING_PARENT_REFERENCE"),
        ("/1/inherits/0/digest", json!("v2"), "STALE_PARENT"),
        ("/1/result", json!("edition"), "NOT_INDEPENDENT"),
    ] {
        let mut other = c.clone();
        *other.pointer_mut(path).unwrap() = bad;
        assert_eq!(check(&p, &other), Err(code));
    }
    let mut other = c.clone();
    for i in 0..2 {
        other[i]["track"] = json!("fast");
    }
    assert_eq!(check(&p, &other), Err("RECONSIDER_SPLIT"));
    p["state"] = json!("PENDING");
    assert_eq!(check(&p, &c), Err("SPLIT_NOT_CONFIRMED"));
}
fn report(j: &Joint, left: &Value, right: &Value) -> Value {
    json!({"plan":j.plan,"from":pin(left).unwrap(),"to":pin(right).unwrap(),
        "observations":[{"id":"R1","actual":"verified version","status":"match"}]})
}
#[test]
fn align_before_prototype_preserve_old_edition_and_check_goal_again() {
    let (p, c) = setup();
    let scope = check(&p, &c).unwrap();
    let edge = json!({"from":"produce","to":"lesson"});
    let plan = json!({"edge":pin(&edge).unwrap(),"parent":pin(&scope).unwrap(),"checks":["R1"]});
    let mut j = Joint::freeze(&scope, &edge, &plan).unwrap();
    let mut boundary = json!({});
    for k in CONTRACT {
        boundary[k] = json!(k)
    }
    boundary["state"] = json!("published");
    let l = json!({"gate":2,"id":"produce","output":boundary,"design":"producer-v1"});
    let mut r = json!({"gate":2,"id":"lesson","input":boundary,"design":"consumer-v1"});
    r["input"]["state"] = json!("online");
    r["mapping"]["state"] =
        json!({"from":"published","to":"online","trigger":"publish","authority":"invented"});
    let stale = report(&j, &l, &r);
    for status in ["conflict", "unknown"] {
        let mut uncertain = stale.clone();
        uncertain["observations"][0]["status"] = json!(status);
        let repair = j.before_prototype(&scope, &l, &r, &uncertain).unwrap();
        assert_eq!(repair["conflicts"], json!(["state"]));
        assert_eq!(repair["unresolved"], json!(["R1"]));
        assert_eq!(repair["return_gate"], 2);
        assert!(repair.get("ready").is_none() && j.mechanism.is_none());
    }
    let mut missing = stale.clone();
    missing["observations"] = json!([]);
    assert_eq!(
        j.before_prototype(&scope, &l, &r, &missing),
        Err("UNRESOLVED_RISK")
    );
    assert_eq!(
        j.before_prototype(&scope, &l, &r, &stale).unwrap()["conflicts"],
        json!(["state"])
    );
    assert_eq!(
        j.delivery(&scope, &l, &r, &stale),
        Err("MECHANISM_REQUIRED")
    );
    r["mapping"]["state"]["authority"] = c[0]["inherits"][0]["digest"].clone();
    assert_eq!(
        j.before_prototype(&scope, &l, &r, &stale),
        Err("STALE_PAIR")
    );
    let mut unknown = report(&j, &l, &r);
    unknown["observations"][0]["status"] = json!("unknown");
    assert_eq!(
        j.before_prototype(&scope, &l, &r, &unknown),
        Err("UNRESOLVED_RISK")
    );
    let ready = j
        .before_prototype(&scope, &l, &r, &report(&j, &l, &r))
        .unwrap();
    let mut parts = json!([]);
    for id in ["produce", "lesson"] {
        parts
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"state":"CLOSED","gate":4,
        "package":id,"selection":scope["selection"],"joints":[ready["ready"]]}))
    }
    parts[0]["design"] = l["design"].clone();
    parts[1]["design"] = r["design"].clone();
    let mut rev = report(&j, &parts[0], &parts[1]);
    rev["journey"] = json!({"create":"v2","handoff":"publish","consume":"new session v2","change":"revoke v2",
        "recover":"restore","compatibility":"old session v1","order":"content first"});
    rev["resolved"] = json!(true);
    let mut goals = json!({"scope":pin(&scope).unwrap(),"packages":pin(&parts).unwrap(),"result":"old and new ok","resolved":false});
    assert_eq!(journey(&scope, &parts, &[], &goals), Err("INCOMPLETE_SET"));
    assert_eq!(
        journey(&scope, &parts, &[(&j, &rev)], &goals),
        Err("OPEN_GOAL")
    );
    goals["resolved"] = json!(true);
    assert!(journey(&scope, &parts, &[(&j, &rev)], &goals).is_ok());
    let mut mismatch = parts.clone();
    mismatch[0]["package"] = json!("replacement");
    assert_eq!(
        journey(&scope, &mismatch, &[(&j, &rev)], &goals),
        Err("STALE_PAIR")
    );
    // Both final reviewer and goal summary may agree about a new package.
    // They cannot transfer a G2 check to another generation of the design.
    for (i, design) in [(0, json!("producer-v2")), (1, Value::Null)] {
        let mut changed = parts.clone();
        changed[i]["design"] = design;
        let mut new_review = rev.clone();
        new_review["from"] = json!(pin(&changed[0]).unwrap());
        new_review["to"] = json!(pin(&changed[1]).unwrap());
        let mut confirmed = goals.clone();
        confirmed["packages"] = json!(pin(&changed).unwrap());
        assert_eq!(
            journey(&scope, &changed, &[(&j, &new_review)], &confirmed),
            Err("STALE_DESIGN")
        );
    }
    r["input"]["effective"] = json!("tomorrow");
    assert_eq!(
        j.before_prototype(&scope, &l, &r, &report(&j, &l, &r))
            .unwrap()["return_gate"],
        2
    );
    assert_eq!(
        journey(&scope, &parts, &[(&j, &rev)], &goals),
        Err("MECHANISM_REQUIRED")
    );
}
