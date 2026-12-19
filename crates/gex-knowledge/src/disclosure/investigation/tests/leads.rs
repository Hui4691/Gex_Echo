use super::*;

fn lead(target: &str, destination: &str) -> Value {
    json!({"term":"分类","target":target,"source":"C1","destination":destination})
}

fn seeded(role: &str) -> Scope {
    let mut s = scope(role);
    let mut docs = fixture();
    docs.insert("C1".into(), doc("code", "分类入口"));
    let mut restricted = doc("wiki", "私人标签");
    restricted["roles"] = json!(["W"]);
    docs.insert("X".into(), restricted);
    let mut later = doc("wiki", "后关标签");
    later["gates"] = json!([2]);
    docs.insert("Y".into(), later);
    docs.insert("Z".into(), doc("wiki", "检索标签 权限分组 资源目录"));
    s.research.as_mut().unwrap().test_docs(docs);
    s
}

#[test]
fn filter_role_gate_and_evidence_before_suggesting() {
    for role in ["W", "R1", "R2"] {
        let mut s = seeded(role);
        let mut r = Inquiry::new(&mut s, "trial").unwrap();
        r.seed(&json!([
            lead("后关标签", "Y"),
            lead("错误关联", "Z"),
            lead("私人标签", "X"),
            lead("检索标签", "Z")
        ]))
        .unwrap();
        let res = r
            .read("search_code", &json!({"queries":["分类"],"purpose":"link"}))
            .unwrap();
        assert_eq!(
            res["suggestions"].as_array().unwrap().len(),
            if role == "W" { 2 } else { 1 }
        );
        assert_eq!(res.to_string().contains("私人标签"), role == "W");
        assert!(!res.to_string().contains("后关标签"));
        assert_eq!(r.receipts[0]["sources"].as_array().unwrap().len(), 1);
        assert!(r.originals().is_empty());
    }
}

#[test]
fn hints_respect_query_slots_repo_and_byte_limits() {
    let rows = json!([
        lead("检索标签", "Z"),
        lead("检索标签", "Z"),
        lead("权限分组", "Z"),
        lead("资源目录", "Z")
    ]);
    for (count, repo, expected) in [(1, false, 2), (4, false, 1), (5, false, 0), (1, true, 0)] {
        let mut s = seeded("R1");
        let mut r = Inquiry::new(&mut s, "trial").unwrap();
        r.seed(&rows).unwrap();
        let mut q =
            json!({"queries":&["分类","甲乙","丁戊","辛壬","庚寅"][..count],"purpose":"link"});
        if repo {
            q["repo_id"] = json!("app");
        }
        let res = r.read("search_code", &q).unwrap();
        assert_eq!(res["suggestions"].as_array().map_or(0, Vec::len), expected);
        if expected == 2 {
            assert_eq!(res["suggestions"][1]["target"], "权限分组");
        }
        assert_eq!(r.receipts[0]["bytes"], r.spent);
        let baseline = res["hits"][0].to_string().len();
        assert!(baseline > 0);
        if expected == 0 {
            assert_eq!(baseline, r.spent);
        } else {
            assert!(baseline < r.spent);
        }
        let mut t = seeded("R1");
        let mut exact = Inquiry::new(&mut t, "exact").unwrap();
        exact.seed(&rows).unwrap();
        exact.spent = lookup::BYTES - baseline;
        let narrow = exact.read("search_code", &q).unwrap();
        assert_eq!(narrow["hits"], res["hits"]);
        assert!(narrow.get("suggestions").is_none());
        assert_eq!(narrow["remaining"], 0);
    }
}

#[test]
fn malformed_host_leads_are_rejected_before_loading() {
    for bad in [
        json!(null),
        json!([lead("分类", "Z")]),
        json!([lead("标签", "a\nb")]),
        json!([{"term":"分类"}]),
        json!(vec![lead("标签", "Z"); 33]),
    ] {
        assert_eq!(validate_leads(&bad), Err(BAD));
    }
}
