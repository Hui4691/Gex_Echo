//! Isolated capability probe. The caller supplies only an ephemeral fixture
//! socket and synthetic PNG bytes. Never open a project or accept a file path.
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gex_runtime::pi::Route;
    use std::{env, io::Read, path::Path, sync::atomic::AtomicBool, time::Duration};
    if env::args().nth(1).as_deref() == Some("gateway") {
        return Ok(gex_runtime::pi::gateway()?);
    }
    let home = env::current_dir()?;
    let endpoint = home.join("gateway");
    let pi = env::var("TEST_PI")?;
    let worker = env::var("TEST_WORKER")?;
    let cancel = AtomicBool::new(false);
    let route = Route {
        binary: Path::new(&pi),
        worker: Path::new(&worker),
        endpoint: &endpoint,
        model: "workbuddy/glm-5.3-flash",
        family: "glm",
        worker_family: "deepseek",
        thinking: "off",
        images: true,
        timeout: Duration::from_secs(190),
    };
    let mut png = vec![];
    std::io::stdin().take(65537).read_to_end(&mut png)?;
    if png.len() > 65536 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("FIXTURE".into());
    }
    let prompt = "合成视觉探针。图中是两行四列色块。只按从上至下、从左至右的顺序返回八个色块的颜色。红 R、绿 G、蓝 B、黄 Y。只输出八个大写字母，缺图或无法辨别时回答 UNKNOWN。";
    let answer = route.run_media(
        "R2",
        prompt,
        &gex_core::sha256(&png),
        &cancel,
        None,
        &[&png],
    )?;
    println!(
        "{}",
        serde_json::json!({"evidence":answer.evidence,"answer":answer.text})
    );
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn main() {}
