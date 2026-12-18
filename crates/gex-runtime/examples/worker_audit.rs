//! Offline protocol lab. Never opens a workflow or evaluates an approval.
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Read;
    let mut raw = vec![];
    std::io::stdin()
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    if raw.len() > 16 * 1024 * 1024 {
        return Err("LIMIT".into());
    }
    let v = gex_platform::decode(&raw)?;
    gex_runtime::protocol::worker_trace(
        v["events"].as_str().ok_or("EVENTS")?.as_bytes(),
        v["attempts"].as_array().ok_or("ATTEMPTS")?,
        &v["staged"],
    )?;
    println!("offline worker transcript matched");
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn main() {}
