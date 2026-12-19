use super::*;

/// Address a child through the same actor and selection, never a bare
/// project-wide label. Validated both on claim and while settling a lease.
fn resolve(db: &Connection, f: &Value, id: &str) -> Checked<String> {
    if let Some(key) = f["offer"].as_str() {
        let binding = object(db, key)?;
        if let Some(task) = binding["revision"]["carried"][id].as_str() {
            return Ok(task.to_owned());
        }
    }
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
    let root = text(&f["task"])?.to_owned();
    let actor = text(&f["actor"])?.to_owned();
    let local = text(&f["key"])?.to_owned();
    f.as_object_mut().ok_or(CHANGED)?.remove("offer");
    ensure(resolve(db, f, &local)? == task, "STALE_PARENT")?;
    let row=db.query_row(
        "SELECT c.reason,t.config,t.version,a.gen,a.packet FROM task t JOIN binding b ON b.task=t.id
         JOIN attempt a ON a.task=t.id AND a.gate=1 AND a.head=1 AND a.valid=1 AND a.state='APPROVED'
         JOIN challenge c ON c.task=a.task AND c.gen=a.gen AND c.packet=a.packet AND c.action='APPROVE'
         JOIN decision d ON d.nonce=c.nonce AND d.packet=c.packet
         WHERE t.id=? AND t.paused IS NULL AND b.actor=?",
          params![root,actor],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?))).optional()?;
    let (reason, config, expected, generation, packet) = row.ok_or(Failure("STALE_PARENT"))?;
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
    if binding["revision"]["carried"][&local] == task {
        ensure(
            binding["revision"]["receipt"].is_string()
                && object(db, &expected)?["family_revision"] == binding["revision"]["receipt"],
            "STALE_PARENT",
        )?;
        f["version"] = json!(expected);
        f["packet"] = json!(packet);
        f["generation"] = json!(generation);
        f["selection"] = json!(hash(&choice)?);
    }
    ensure(
        f["packet"] == packet
            && f["generation"] == generation
            && f["version"] == expected
            && hash(&choice)? == f["selection"]
            && parent["task"] == root
            && parent["version"] == expected
            && parent["generation"] == generation
            && binding["owner"] == actor,
        "STALE_PARENT",
    )?;
    f["offer"] = json!(key);
    ensure(resolve(db, f, &local)? == task, "STALE_PARENT")?;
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

    Ok(Some(f.clone()))
}

pub(super) fn witness(
    task: &str,
    version: &Value,
    gate: u8,
    generation: i64,
    pins: &Value,
) -> Checked<String> {
    hash(&json!([
        "retained-release/1",
        task,
        version,
        gate,
        generation,
        pins
    ]))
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
    validate_chain(db, task, &f, &pins, false)?;
    Ok(pins)
}

/// Validate both the current releases and every historical use. For a
/// completed package, every gate from G3 onward must carry its proof.
pub(super) fn delivery_pins(db: &Connection, task: &str) -> Checked<Value> {
    let current_pins = check_dispatch(db, task, 4)?;
    let f = current(db, task)?.ok_or(CHANGED)?;
    validate_chain(db, task, &f, &current_pins, true)?;
    Ok(current_pins)
}

fn validate_chain(
    db: &Connection,
    task: &str,
    f: &Value,
    pins: &Value,
    complete: bool,
) -> Checked<()> {
    let mut earlier =
        db.prepare("SELECT body,gate,gen FROM attempt WHERE task=? AND valid=1 AND gate>=3")?;
    let mut rows = earlier.query([task])?;
    while let Some(row) = rows.next()? {
        let body = parse(&row.get::<_, String>(0)?)?;
        if complete && pins.is_null() {
            ensure(body["joint"].is_null(), "STALE_PAIR")?;
            continue;
        }
        if complete {
            ensure(body["joint"].is_array(), "STALE_PAIR")?;
        }
        if let Some(used) = body.get("joint")
            && used != pins
        {
            // The current edge must already be released above. This exception
            // certifies only the exact old generation retained by the owner.
            let offer = object(db, text(&f["offer"])?)?;
            let id = text(&f["key"])?;
            let generation: i64 = row.get(2)?;
            let version: String =
                db.query_row("SELECT version FROM task WHERE id=?", [task], |r| r.get(0))?;
            let mark = witness(task, &json!(version), row.get(1)?, generation, used)?;
            let revision = &offer["revision"];
            ensure(
                revision["carried"][id] == task
                    && revision["restart"][id].is_null()
                    && revision["proof"]["witnesses"][id][generation.to_string()] == mark,
                "STALE_PAIR",
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_release_is_bound_to_the_exact_historical_gate() {
        let proof = |task: &str, v: &str, g, n, p: &str| {
            witness(task, &json!(v), g, n, &json!([p])).unwrap()
        };
        let expected = proof("c", "v", 3, 4, "r");
        for other in [
            proof("b", "v", 3, 4, "r"),
            proof("c", "u", 3, 4, "r"),
            proof("c", "v", 4, 4, "r"),
            proof("c", "v", 3, 5, "r"),
            proof("c", "v", 3, 4, "s"),
        ] {
            assert_ne!(expected, other);
        }
    }
}
