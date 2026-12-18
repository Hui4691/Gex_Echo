//! Attachments are metadata on the original card. URLs are never fetched.
use super::*;
use gex_core::{Encoding, encode};
const MAX: usize = 128 * 1024;
const IMAGE: usize = 5 * 1024 * 1024;
pub struct Material {
    pub source: Value,
    pub media: BTreeMap<String, Vec<u8>>,
}
impl Material {
    pub fn card<'a>(&'a self, board: &'a str, card: &'a Value, title: &'a str) -> Result<Card<'a>> {
        Ok(Card {
            board,
            id: text(&card["id"])?,
            pane: pane(card)?,
            title,
            source: &self.source,
            media: &self.media,
        })
    }
}
fn limit(name: &str) -> Result<usize> {
    ensure(
        !name.starts_with('.')
            && name.trim() == name
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control)
            && name.len() <= 255,
        "ATTACHMENT_PATH",
    )?;
    match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_lowercase())
        .as_deref()
    {
        Some("png") => Ok(IMAGE),
        Some("txt" | "md") => Ok(MAX),
        _ => Err("ATTACHMENT_TYPE".into()),
    }
}
fn check_image(count: &mut usize, total: &mut usize, size: usize) -> Result<()> {
    *count += 1;
    *total += size;
    ensure(*count <= 4 && *total <= 8 * 1024 * 1024, "IMAGE_LIMIT")
}
fn multica_refs(card: &Value, items: &[Value]) -> Result<()> {
    static REF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/api/attachments/([^/?#\s)]*)").unwrap());
    let mut seen = BTreeSet::new();
    let (mut count, mut total) = (0, 0);
    for item in items {
        let uid = uuid(&item["id"])?;
        ensure(seen.insert(uid), "DUPLICATE_ATTACHMENT")?;
        ensure(
            item["issue_id"] == card["issue_id"]
                && item["workspace_id"] == card["workspace_id"]
                && item["uploader_id"] == card["intake_owner"]
                && item["uploader_type"] == "member"
                && absent(
                    item,
                    &[
                        "comment_id",
                        "chat_message_id",
                        "chat_session_id",
                        "deleted_at",
                    ],
                ),
            "ATTACHMENT_SCOPE",
        )?;
        let max = limit(text(&item["filename"])?)?;
        let size = item["size_bytes"]
            .as_u64()
            .filter(|n| (1..=max as u64).contains(n))
            .ok_or("FILE_SIZE")? as usize;
        if max == IMAGE {
            check_image(&mut count, &mut total, size)?;
        }
    }
    for m in REF.captures_iter(card["body"].as_str().unwrap_or("")) {
        ensure(seen.contains(&m[1]), "ATTACHMENT_UNAVAILABLE")?;
    }
    Ok(())
}
fn alma_data(card: &Value, item: &Value) -> Result<(String, Vec<u8>)> {
    let raw = item
        .as_str()
        .or_else(|| item["path"].as_str())
        .or_else(|| item["localPath"].as_str())
        .ok_or("ATTACHMENT_PATH")?;
    let path = Path::new(raw);
    let dir = home()?
        .join(".config/alma/boards")
        .join(text(&card["boardId"])?)
        .join("attachments")
        .join(text(&card["id"])?);
    ensure(path.parent() == Some(&dir), "ATTACHMENT_PATH")?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("ATTACHMENT_PATH")?;
    owned(path, false)?;
    let data = read_regular(path, limit(name)?, false)?;
    for k in ["size", "bytes"] {
        if let Some(n) = item.get(k) {
            ensure(n == data.len(), "ATTACHMENT_CHANGED")?;
        }
    }
    Ok((name.to_owned(), data))
}
pub fn prepare(driver: &Driver, name: &str, card: &Value, title: &str) -> Result<Material> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)https?://").unwrap());
    static ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^https?://\S+$").unwrap());
    let body = if card["body"].is_null() {
        ""
    } else {
        string(&card["body"])?.trim()
    };
    let first = if body.is_empty() {
        title.to_owned()
    } else {
        format!("{title}\n{body}")
    };
    ensure(!first.contains('\0') && first.len() <= MAX, "CARD_TEXT")?;
    let mut entries = json!({"row1":first});
    let items = array(&card["attachments"])?;
    ensure(items.len() <= 12, "ATTACHMENT_COUNT")?;
    if matches!(driver, Driver::Multica(_)) {
        multica_refs(card, items)?;
    }
    let mut images = vec![];
    let (mut count, mut total) = (0, 0);
    for item in items {
        let (name, data) = match driver {
            Driver::Alma(_) => alma_data(card, item)?,
            Driver::Multica(mc) => {
                let size = item["size_bytes"].as_u64().ok_or("FILE_SIZE")? as usize;
                let data = mc.download(uuid(&item["id"])?, size)?;
                ensure(data.len() == size, "ATTACHMENT_CHANGED")?;
                (text(&item["filename"])?.to_owned(), data)
            }
        };
        ensure(
            item["sha256"].is_null() || item["sha256"] == sha256(&data),
            "ATTACHMENT_CHANGED",
        )?;
        if limit(&name)? == IMAGE {
            check_image(&mut count, &mut total, data.len())?;
            images.push(data);
            entries["row1"] = json!(format!(
                "{}\n附图 {count} · {name}",
                text(&entries["row1"])?
            ));
        } else {
            let decoded = std::str::from_utf8(&data).map_err(|_| "ATTACHMENT_UTF8")?;
            let extra = decoded.strip_prefix('\u{feff}').unwrap_or(decoded);
            ensure(
                !extra.trim().is_empty() && !extra.contains('\0'),
                "ATTACHMENT_TEXT",
            )?;
            let n = map(&entries)?.len() + 1;
            entries[format!("row{n}")] = json!(format!("附件 · {name}\n{extra}"));
        }
    }
    let hashes = gex_runtime::protocol::manifest(
        &images.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        false,
    )
    .map_err(|_| "INVALID_PNG")?;
    let refs = images
        .iter()
        .zip(&hashes)
        .map(|(data, key)| json!({"row":1,"size":data.len(),"sha256":key}))
        .collect::<Vec<_>>();
    let mut scope = format!(
        "{name} / {}",
        title
            .lines()
            .next()
            .ok_or("CARD_TEXT")?
            .chars()
            .take(100)
            .collect::<String>()
    );
    if map(&entries)?
        .values()
        .any(|v| v.as_str().is_some_and(|s| LINK.is_match(s)))
    {
        ensure(
            !items.is_empty() || !ONLY.is_match(if body.is_empty() { title } else { body }),
            "LINK_TEXT_REQUIRED",
        )?;
        scope.push_str("（只收到卡片与附件，链接内容未读取，缺少依据请先澄清）");
    }
    let source = json!({"scope":scope,"entries":entries,"media":refs});
    ensure(
        encode(&source, Encoding::Prompt)?.len() <= MAX,
        "SOURCE_TOO_LARGE",
    )?;
    Ok(Material {
        source,
        media: hashes.into_iter().zip(images).collect(),
    })
}
