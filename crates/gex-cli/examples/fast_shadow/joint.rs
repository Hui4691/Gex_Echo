//! Only synthetic child chains. Never loads caller files, issue IDs or prompts.
use gex_core::{checks::compose, digest, sha256, workflow::portfolio::split};
use gex_delivery::{
    export,
    portfolio::{Child, design, journey},
};
use gex_engine::{Engine, joint::Trial};
use gex_platform::Result;
use serde_json::{Value, json};

fn pin(item: &Value) -> String {
    digest(item).unwrap()
}

fn chain(id: &str) -> Result<(Value, Vec<Value>, Vec<u8>)> {
    let fixture: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/booking.json")).unwrap();
    let answers = &fixture["codex"];
    let prior = json!([
        answers[0]["candidate"],
        answers[1]["candidate"],
        answers[2]["candidate"]
    ]);
    let draft = compose::compose(&prior, &answers[3]["candidate"])?;
    let rows: Vec<_> = prior
        .as_array()
        .unwrap()
        .iter()
        .chain([&draft])
        .enumerate()
        .map(|(i, v)| {
            json!({"gate":i+1,"generation":i+1,"original":v,"candidate":pin(v),
            "packet":sha256(id.as_bytes()),"review":"synthetic","approved":true})
        })
        .collect();
    let head = json!({"deployment_scope":"offline/test","workflow":"v2","state":"CLOSED","gate":4,
        "source":"local","source_ids":["row1"],"version":sha256(b"version"),"task_id":id,
        "rev":1,"generation":4,"candidate":rows[3]["candidate"],"packet":rows[3]["packet"]});
    let bytes = export(&head, &rows)?.0;
    Ok((head, rows, bytes))
}
pub(super) fn run(
    engine: &Engine<'_>,
    current: &dyn Fn() -> Result<()>,
    mode: &str,
) -> Result<Value> {
    let rule = json!({"id":"D1","version":"v1","status":"active","decision":"共同决定 只认首单",
                     "applies_to":["booking","frontdesk"]});
    let other = json!({"id":"D2","version":"v1","status":"active","decision":"PRIVATE_UNRELATED",
                     "applies_to":["booking"]});
    let parent = json!({"gate":1,"task":"root","need":"预约不重占","state":"APPROVED",
                     "packet":"p","decisions":[rule,other],"private":"NEVER_SEND_07"});
    let mut proposals = json!([]);
    for (id, result, deps) in [
        ("booking", "完成预约", json!([])),
        ("frontdesk", "接待核对", json!(["booking"])),
    ] {
        let mut refs = json!([{"id":"D1","version":"v1","digest":pin(&rule)}]);
        if id == "booking" {
            refs.as_array_mut()
                .unwrap()
                .push(json!({"id":"D2","version":"v1","digest":pin(&other)}));
        }
        proposals.as_array_mut().unwrap().push(
            json!({"id":id,"result":result,"owner":"host","success":result,
            "independent":true,"track":"standard","requires":deps,"inherits":refs}),
        );
    }
    let approved = json!({"action":"SPLIT","parent":pin(&parent),"children":pin(&proposals)});
    let scope = split(&parent, &proposals, &approved)?;
    let edge = json!({"from":"booking","to":"frontdesk"});
    let mut trial = Trial::new(engine, &parent, &proposals, &approved, &edge, current)?;
    let (a, ra, za) = chain("booking")?;
    let (b, rb, zb) = chain("frontdesk")?;
    let boundary = json!({"object":"reservation","key":"id","role":"staff","state":"RESERVED_ONLY",
        "effective":"now","exception":"conflict","idempotence":"id","owner":"staff"});
    let left = json!({"id":"booking","gate":2,"output":boundary,"design":design(&a,&ra[1])?,"private":"NEVER_SEND_07"});
    let mut right = json!({"id":"frontdesk","gate":2,"input":boundary,"design":design(&b,&rb[1])?});
    if mode == "conflict" {
        right["input"]["state"] = json!("CHECKED_IN")
    }
    let mechanism = trial.mechanism(&left, &right);
    assert_eq!(trial.mechanism(&left, &right), Err("STALE"));
    let outcome=mechanism.and_then(|ready|{
        let Some(seal)=ready["ready"].as_str() else {return Ok(ready)};
        let seals=[seal.to_owned()];
        let selection=scope["selection"].as_str().unwrap();
        let children=[Child{id:"booking",status:&a,rows:&ra,archive:&za,selection,joints:&seals},
                      Child{id:"frontdesk",status:&b,rows:&rb,archive:&zb,selection,joints:&seals}];
        let packages=json!([children[0].projection()?,children[1].projection()?]);
        let quote="同一时段只接受首个预约";
        let (joint,review)=trial.delivery([&children[0],&children[1]],[quote,if mode=="badquote"{"unbound"}else{quote}])?;
        let goals=json!({"scope":pin(&scope),"packages":pin(&packages),"resolved":review["resolved"],"result":review["journey"]["consume"]});
        journey(&scope,"offline/test",&children,&[(joint,&review)],&goals)
    });
    Ok(
        json!({"result":outcome.unwrap_or_else(|e|json!({"err":e})),"runs":trial.runs(),"reports":trial.observations()}),
    )
}
