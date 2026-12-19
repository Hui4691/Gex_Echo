use super::*;

/// Address a child through the same actor and selection, never a bare
/// project-wide label. Validated both on claim and while settling a lease.
fn resolve(db: &Connection, f: &Value, id: &str) -> Checked<String> {
    db.query_row(
        "SELECT task FROM binding WHERE actor=? AND external_id=?",
        params![text(&f["actor"])?, child_alias(text(&f["selection"])?, id)?],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Failure("STALE_PARENT"))
}

pub(super) fn current(db: &Connection, task: &str) -> Checked<Option<Value>> {
    let child: Option<String> = db
        .query_row(
            "SELECT version FROM task WHERE id=? AND origin='split-child'",
            [task],
            |r| r.get(0),
        )
        .optional()?;
    let Some(version) = child else {
        return Ok(None);
    };
    let mut source = object(db, &version)?;
    let f = source.get_mut("family").ok_or(CHANGED)?;
    let root = text(&f["task"])?;
    let actor = text(&f["actor"])?;
    let packet = text(&f["packet"])?;
    let expected = text(&f["version"])?;
    let generation = f["generation"].as_i64().ok_or(CHANGED)?;
    let row:Option<(String,String)>=db.query_row(
        "SELECT c.reason,t.config FROM task t JOIN binding b ON b.task=t.id
         JOIN attempt a ON a.task=t.id AND a.gen=? AND a.gate=1 AND a.head=1 AND a.valid=1 AND a.state='APPROVED'
         JOIN challenge c ON c.task=a.task AND c.gen=a.gen AND c.packet=a.packet AND c.action='APPROVE'
         JOIN decision d ON d.nonce=c.nonce AND d.packet=c.packet
         WHERE t.id=? AND t.version=? AND t.paused IS NULL AND b.actor=? AND a.packet=?",
          params![generation,root,expected,actor,packet],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let (reason, config) = row.ok_or(Failure("STALE_PARENT"))?;
    let profile = parse(&config)?;
    ensure(
        profile["actors"]
            .as_array()
            .is_some_and(|a| a.contains(&f["actor"]))
            && profile["owner_actor"].as_str().unwrap_or("local") == actor,
        "NOT_AVAILABLE",
    )?;
    let key = reason.strip_prefix("split/1/").ok_or(CHANGED)?;
    let binding = object(db, key)?;
    let mut parent = binding["parent"].clone();
    parent["packet"] = json!(packet);
    parent["state"] = json!("APPROVED");
    let choice = json!({"action":"SPLIT","parent":hash(&parent)?,"children":hash(&binding["children"])?,"offer":key});
    ensure(
        hash(&choice)? == f["selection"]
            && parent["task"] == root
            && parent["version"] == expected
            && parent["generation"] == generation
            && binding["owner"] == actor,
        "STALE_PARENT",
    )?;
    let local = text(&f["key"])?;
    ensure(resolve(db, f, local)? == task, "STALE_PARENT")?;
    let rows = binding["children"].as_array().ok_or(CHANGED)?;
    let scope = rows.iter().find(|r| r["id"] == local).ok_or(CHANGED)?;
    ensure(scope["requires"] == f["requires"], "STALE_PARENT")?;
    f["downstream"] = json!(
        rows.iter()
            .filter(|r| r["requires"]
                .as_array()
                .is_some_and(|a| a.contains(&scope["id"])))
            .map(|r| &r["id"])
            .collect::<Vec<_>>()
    );
    f["offer"] = json!(key);
    Ok(Some(f.clone()))
}

pub(crate) fn check_dispatch(db: &Connection, task: &str, gate: u8) -> Checked<Value> {
    let Some(f) = current(db, task)? else {
        return Ok(Value::Null);
    };
    if gate < 2 {
        return Ok(Value::Null);
    }
    let deps = f["requires"].as_array().ok_or(CHANGED)?;
    for dep in deps {
        let upstream = resolve(db, &f, text(dep)?)?;
        ensure(db.prepare("SELECT 1 FROM attempt a JOIN task t ON t.id=a.task
              WHERE a.task=? AND a.valid=1 AND a.gate=2 AND a.state='APPROVED' AND a.packet IS NOT NULL
              AND t.paused IS NULL")?.exists([upstream])?,"WAIT_UPSTREAM_DESIGN")?;
    }
    let mut seals = vec![];
    if gate >= 3 {
        for dep in deps {
            let from = resolve(db, &f, text(dep)?)?;
            seals.push(pair::release(db, &from, task)?);
        }
        for child in f["downstream"].as_array().ok_or(CHANGED)? {
            let to = resolve(db, &f, text(child)?)?;
            seals.push(pair::release(db, task, &to)?);
        }
    }
    if seals.is_empty() {
        return Ok(Value::Null);
    }
    let pins = json!(seals);
    let mut earlier =
        db.prepare("SELECT body FROM attempt WHERE task=? AND valid=1 AND gate>=3")?;
    let mut rows = earlier.query([task])?;
    while let Some(row) = rows.next()? {
        let body = parse(&row.get::<_, String>(0)?)?;
        if let Some(used) = body.get("joint") {
            ensure(used == &pins, "STALE_PAIR")?;
        }
    }
    Ok(pins)
}
