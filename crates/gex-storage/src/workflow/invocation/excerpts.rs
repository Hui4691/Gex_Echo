//! Keep only locations for re-opening in the next gate's filtered archive.
//! Never forward a tool receipt, search hit, model rationale or copied text.
use super::*;

pub(super) fn collect(proof: &Value, gate: u8, out: &mut Vec<Value>) {
    let mut add = |r: &Value| {
        if matches!(r["kind"].as_str(), Some("wiki" | "code")) && r.get("excerpt").is_none() {
            out.push(json!({"gate":gate,"id":r["id"],"start":r["start"],"end":r["end"],"hash":r["hash"]}));
        }
    };
    for r in proof["usage"]["reads"].as_array().into_iter().flatten() {
        if r["origin"] == "research" && r["action"] == "OPEN" {
            add(r);
        }
    }
    let Some(refs) = proof["evidence_refs"].as_array() else {
        return;
    };
    for read in proof["disclosures"].as_array().into_iter().flatten() {
        if read["phase"] == proof["phase"]
            && read["tool"] == "read_source"
            && read["ref"].is_string()
            && refs.contains(&read["ref"])
        {
            for r in read["sources"].as_array().into_iter().flatten() {
                add(r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_adopted_originals_from_the_same_phase_are_reopened() {
        let row =
            json!({"id":"C1","kind":"code","start":1,"end":2,"hash":"pin","text":"never copy"});
        let receipt = json!({"tool":"read_source","ref":"r","phase":"R1","sources":[row]});
        let proof = json!({"phase":"R1","evidence_refs":["r"],"disclosures":[receipt]});
        let mut refs = vec![];
        collect(&proof, 1, &mut refs);
        assert_eq!(
            refs,
            vec![json!({"gate":1,"id":"C1","start":1,"end":2,"hash":"pin"})]
        );
        for (key, v) in [
            ("phase", "W"),
            ("ref", "unselected"),
            ("tool", "search_code"),
        ] {
            let mut bad = proof.clone();
            bad["disclosures"][0][key] = json!(v);
            collect(&bad, 1, &mut refs);
        }
        let mut bad = proof;
        bad["disclosures"][0]["sources"][0]["excerpt"] = json!(true);
        collect(&bad, 1, &mut refs);
        assert_eq!(refs.len(), 1);
    }
}
