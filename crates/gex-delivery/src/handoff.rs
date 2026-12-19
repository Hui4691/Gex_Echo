//! Re-open the final ZIP using only the supplied bytes and digest. Re-seal
//! mutations so the tests exercise the manifest checks, not the outer hash.
use super::{archive, bundle};
use gex_core::{checks::compose, digest, sha256};
use serde_json::{Value, json};

fn signed_booking(html: bool, guide: bool) -> (Value, Vec<Value>) {
    let fixture: Value =
        serde_json::from_str(include_str!("../../gex-cli/tests/fixtures/booking.json")).unwrap();
    let mut prior = json!([
        fixture["codex"][0]["candidate"],
        fixture["codex"][1]["candidate"],
        fixture["codex"][2]["candidate"]
    ]);
    if html {
        let files = &mut prior[2]["files"];
        files.as_object_mut().unwrap().remove("demo.md");
        files["prototype.html"] = json!(
            r#"<html><body id="room"><button data-pm="send">预约</button><script>void 0</script></body></html>"#
        );
        files["map.md"] = json!(
            files["map.md"]
                .as_str()
                .unwrap()
                .replace("节点", "页面")
                .replace("| - |", "| #room |")
                + "\nS1: send"
        );
    }
    let mut delta = fixture["codex"][3]["candidate"].clone();
    delta["guide"] = json!(guide);
    let draft = compose::compose(&prior, &delta).unwrap();
    let mut rows = vec![];
    for (i, original) in prior.as_array().unwrap().iter().chain([&draft]).enumerate() {
        rows.push(json!({"gate":i+1,"generation":i+1,"original":original,"candidate":digest(original).unwrap(),
            "packet":sha256(b"packet"),"review":"synthetic","approved":true}));
    }
    let head = json!({"deployment_scope":"offline/test","workflow":"v2","state":"CLOSED","gate":4,
        "source":"local","source_ids":["row1"],"version":sha256(b"version"),"task_id":"booking",
        "rev":1,"generation":4,"candidate":rows[3]["candidate"],"packet":rows[3]["packet"]});
    (head, rows)
}

fn booking(html: bool, guide: bool) -> (Value, Value) {
    let (head, rows) = signed_booking(html, guide);
    let bytes = bundle::export(&head, &rows).unwrap().0;
    archive::read(&bytes).unwrap()
}

fn check(manifest: &Value, files: &Value) -> Result<Value, &'static str> {
    let bytes = archive::write(manifest, files)?;
    bundle::verify(&bytes, &sha256(&bytes), true)
}

#[test]
fn handoff_requires_the_exact_entry_and_consumers() {
    for (html, guide) in [(true, true), (false, false)] {
        let (m, files) = booking(html, guide);
        let entry = if html {
            "G3/prototype.html"
        } else {
            "G3/demo.md"
        };
        assert_eq!(check(&m, &files).unwrap()["identity_attested"], false);
        let mut missing = m.clone();
        missing["sources"]
            .as_object_mut()
            .unwrap()
            .remove(entry)
            .unwrap();
        assert_eq!(check(&missing, &files), Err("STALE_SOURCE"));
        let mut wrong = m.clone();
        wrong["sources"][entry]["uses"] = json!(["prd.md"]);
        assert_eq!(check(&wrong, &files), Err("STALE_SOURCE"));
        let mut extra = m.clone();
        extra["sources"]["G2/extra.md"] = m["sources"][entry].clone();
        assert_eq!(check(&extra, &files), Err("STALE_SOURCE"));
        let mut swapped = m.clone();
        swapped["sources"]["G3/controls.md"]["blocks"] = json!({"P2":sha256(b"wrong")});
        assert_eq!(check(&swapped, &files), Err("STALE_SOURCE"));
        if guide {
            let mut detached = m.clone();
            detached["sources"]["G3/map.md"]["uses"]
                .as_array_mut()
                .unwrap()
                .pop();
            assert_eq!(check(&detached, &files), Err("STALE_SOURCE"));
        }
    }
}

#[test]
fn handoff_rechecks_map_links_and_scenarios_after_repack() {
    let (m, files) = booking(true, false);
    for (name, old, new, error) in [
        (
            "prototype.html",
            "id=\"room\"",
            "id=\"other\"",
            "INVALID_ANCHOR",
        ),
        (
            "prototype.html",
            "data-pm=\"send\"",
            "data-pm=\"next\"",
            "CHECK_CONTROLS",
        ),
        (
            "map.md",
            "S1: send",
            "S2: send",
            "MAP_NEEDS_ONE_PATH_PER_SCENARIO",
        ),
        ("map.md", "| S1 |", "| S2 |", "SCENARIO_MISMATCH"),
        (
            "prd.md",
            "prototype.html#room",
            "prototype.html#absent",
            "STALE_PAGE_LINK",
        ),
    ] {
        let mut changed = m.clone();
        let mut contents = files.clone();
        let body = files[name].as_str().unwrap().replace(old, new);
        assert_ne!(files[name], body);
        let hash = json!(sha256(body.as_bytes()));
        contents[name] = json!(body);
        changed["files"][name] = hash.clone();
        if name != "prd.md" {
            changed["sources"][format!("G3/{name}")]["sha256"] = hash;
        }
        assert_eq!(check(&changed, &contents), Err(error), "{name} {old}");
    }
}

#[test]
fn parent_replays_two_signed_chains_and_the_exact_design_pair() {
    use super::portfolio::{Child, design, journey};
    use gex_core::workflow::portfolio::{Joint, split};
    let pin = |v: &Value| digest(v).unwrap();
    let decision =
        json!({"id":"D1","version":"v1","status":"active","applies_to":["booking","frontdesk"]});
    let parent =
        json!({"gate":1,"task":"root","state":"APPROVED","packet":"p","decisions":[decision]});
    let mut proposals = vec![];
    for (task, result, deps) in [
        ("booking", "reserve", json!([])),
        ("frontdesk", "check in", json!(["booking"])),
    ] {
        proposals.push(
            json!({"id":task,"result":result,"owner":"host","success":result,
           "independent":true,"track":"standard","requires":deps,
           "inherits":[{"id":"D1","version":"v1","digest":pin(&decision)}]}),
        );
    }
    let proposals = json!(proposals);
    let scope = split(
        &parent,
        &proposals,
        &json!({"action":"SPLIT","parent":pin(&parent),"children":pin(&proposals)}),
    )
    .unwrap();
    let edge = json!({"from":"booking","to":"frontdesk"});
    let plan = json!({"checks":["state"],"parent":pin(&scope),"edge":pin(&edge)});
    let mut joint = Joint::freeze(&scope, &edge, &plan).unwrap();
    let (a, ra) = signed_booking(true, true);
    let (mut b, rb) = signed_booking(false, false);
    b["task_id"] = json!("frontdesk");
    let boundary = json!({"object":"reservation","key":"id","role":"staff","state":"reserved","effective":"now","exception":"conflict","idempotence":"id","owner":"staff"});
    let left =
        json!({"id":"booking","gate":2,"output":boundary,"design":design(&a,&ra[1]).unwrap()});
    let right =
        json!({"id":"frontdesk","gate":2,"input":boundary,"design":design(&b,&rb[1]).unwrap()});
    let review = |left: &Value, right: &Value| {
        json!({"from":pin(left),"to":pin(right),"plan":pin(&plan),
        "observations":[{"id":"state","actual":"reservation visible","status":"match"}]})
    };
    let ready = joint
        .before_prototype(&scope, &left, &right, &review(&left, &right))
        .unwrap();
    let seals = [ready["ready"].as_str().unwrap().to_owned()];
    let selection = scope["selection"].as_str().unwrap();
    let za = bundle::export(&a, &ra).unwrap().0;
    let zb = bundle::export(&b, &rb).unwrap().0;
    let mut children = [
        Child {
            id: "booking",
            status: &a,
            rows: &ra,
            archive: &za,
            selection,
            joints: &seals,
        },
        Child {
            id: "frontdesk",
            status: &b,
            rows: &rb,
            archive: &zb,
            selection,
            joints: &seals,
        },
    ];
    let finish = |children: &[Child<'_>]| {
        let packages = json!([children[0].projection()?, children[1].projection()?]);
        let goals = json!({"scope":pin(&scope),"packages":pin(&packages),"result":"checked","resolved":true});
        let mut final_check = review(&packages[0], &packages[1]);
        final_check["journey"] = json!({"create":"book","handoff":"identifier","consume":"check in",
          "change":"replace","recover":"restore","order":"producer first","compatibility":"keep old"});
        final_check["resolved"] = json!(true);
        journey(
            &scope,
            "offline/test",
            children,
            &[(&joint, &final_check)],
            &goals,
        )
    };
    assert_eq!(finish(&children).unwrap()["simulation"], true);
    children[1].archive = &za;
    assert_eq!(finish(&children), Err("PACKAGE_MISMATCH"));
    children[1].archive = &zb;
    children[1].selection = "old";
    assert_eq!(finish(&children), Err("STALE_PAIR"));
    children[1].selection = selection;
    let mut unsigned = rb.clone();
    unsigned[1]["approved"] = json!(false);
    children[1].rows = &unsigned;
    assert_eq!(finish(&children), Err("NO_DELIVERY"));
    // A valid new ZIP and matching final review do not renew the original G2 review.
    let mut revised = b.clone();
    let mut rows = rb.clone();
    for (row, generation) in rows[1..].iter_mut().zip(5..8) {
        row["generation"] = json!(generation);
    }
    revised["generation"] = json!(7);
    let new_zip = bundle::export(&revised, &rows).unwrap().0;
    children[1].rows = &rows;
    children[1].status = &revised;
    children[1].archive = &new_zip;
    assert_eq!(finish(&children), Err("STALE_DESIGN"));
}
