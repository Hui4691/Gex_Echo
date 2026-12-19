//! Exact, side-effect-free route failure hints for CLI and board surfaces.

const HINTS: [(&str, &str); 17] = [
    (
        "PI_ENDPOINT",
        "验收端 Pi 的本地离线网关不可用或权限错误，请联系管理员检查网关。",
    ),
    (
        "WORKER_ENDPOINT",
        "工作端 Codex 的本地离线网关不可用或权限错误，请联系管理员检查网关。",
    ),
    (
        "ROUTE_ALIAS",
        "验收端 Pi 与工作端 Codex 共用了同一文件或套接字，请联系管理员分别配置。",
    ),
    (
        "ROUTE_PATH",
        "验收端 Pi 与工作端 Codex 的路径配置无效，请联系管理员为程序和套接字分别配置独立的绝对路径。",
    ),
    (
        "PI_BINARY",
        "验收端 Pi 的安装文件或权限异常，请联系管理员检查安装文件和权限。",
    ),
    (
        "WORKER_BINARY",
        "工作端 Codex 的安装文件或权限异常，请联系管理员检查安装文件和权限。",
    ),
    (
        "PI_VERSION",
        "验收端 Pi 版本不符合要求，请联系管理员确认使用 Pi 1.4.0。",
    ),
    (
        "WORKER_VERSION",
        "工作端 Codex 版本不符合要求，请联系管理员确认使用 Codex 0.177.4。",
    ),
    (
        "PI_MODEL_MISMATCH",
        "验收端 Pi 的模型选择或身份不匹配，请联系管理员核对模型配置。",
    ),
    (
        "WORKER_MODEL",
        "工作端 Codex 的模型选择或身份不匹配，请联系管理员核对模型配置。",
    ),
    (
        "PI_IMAGE_UNAVAILABLE",
        "验收端 Pi 不支持图像输入，请联系管理员恢复图像验收能力。",
    ),
    (
        "PI_IMAGE_MISMATCH",
        "验收端 Pi 收到的截图未通过完整性校验，请联系管理员检查截图。",
    ),
    (
        "PI_RESPONSE_REUSED",
        "验收端 Pi 返回了已使用的响应编号，当前验收已暂停。请联系管理员核对网关回执，确认响应编号唯一。",
    ),
    (
        "PI_RECEIPT",
        "验收端 Pi 的用量回执缺失或不匹配，请联系管理员核对用量记录。",
    ),
    (
        "WORKER_RECEIPT",
        "工作端 Codex 的用量回执缺失或不匹配，请联系管理员核对用量记录。",
    ),
    (
        "PI_TIMEOUT",
        "验收端 Pi 的超时配置无效，应在 1 到 900 秒之间，请联系管理员修正。",
    ),
    (
        "ROUTE_CHANGED",
        "路由配置已变更，请联系管理员恢复最初绑定的配置。",
    ),
];

/// Returns a hint for an exact recognized code; unknown or non-exact input yields `None`.
pub(crate) fn route_hint(code: &str) -> Option<&'static str> {
    HINTS.iter().find(|(c, _)| *c == code).map(|(_, h)| *h)
}

#[cfg(test)]
mod tests {
    use super::{HINTS, route_hint};

    const CASES: [(&str, &str, &str); 17] = [
        ("PI_ENDPOINT", "本地离线网关 不可用 权限", ""),
        ("WORKER_ENDPOINT", "本地离线网关 不可用 权限", ""),
        ("ROUTE_ALIAS", "共用 文件 套接字 分别配置", ""),
        ("ROUTE_PATH", "路径配置无效 独立 绝对路径", ""),
        ("PI_BINARY", "安装文件 权限", ""),
        ("WORKER_BINARY", "安装文件 权限", ""),
        ("PI_VERSION", "版本 1.4.0", "0.177.4"),
        ("WORKER_VERSION", "版本 0.177.4", "1.4.0"),
        ("PI_MODEL_MISMATCH", "模型选择 身份 不匹配", ""),
        ("WORKER_MODEL", "模型选择 身份 不匹配", ""),
        ("PI_IMAGE_UNAVAILABLE", "不支持图像输入", "镜像"),
        ("PI_IMAGE_MISMATCH", "截图 完整性校验", "镜像"),
        (
            "PI_RESPONSE_REUSED",
            "已使用 响应编号 核对网关回执 唯一",
            "通过",
        ),
        ("PI_RECEIPT", "用量回执 缺失或不匹配", ""),
        ("WORKER_RECEIPT", "用量回执 缺失或不匹配", ""),
        ("PI_TIMEOUT", "超时配置无效 1 到 900 秒", "导致超时"),
        ("ROUTE_CHANGED", "已变更 恢复最初绑定的配置", ""),
    ];

    fn hint(code: &str) -> &'static str {
        route_hint(code).unwrap_or_else(|| panic!("expected hint for {code}"))
    }

    #[test]
    fn table_covers_exact_codes_roles_and_semantics() {
        assert_eq!(HINTS.len(), CASES.len());
        for (code, required, forbidden) in CASES {
            assert!(HINTS.iter().any(|(known, _)| *known == code), "{code}");
            let text = hint(code);
            for word in required.split(' ') {
                assert!(text.contains(word), "{code} missing {word}");
            }
            assert!(
                forbidden.is_empty() || !text.contains(forbidden),
                "{code} contains {forbidden}"
            );
            assert!(!text.contains("改用文本") && !text.contains("跳过"));
            assert!(text.contains("管理员") && text.ends_with('。'), "{code}");
            if code.starts_with("PI_") {
                assert!(
                    text.contains("验收端 Pi")
                        && !text.contains("工作端")
                        && !text.contains("Codex"),
                    "{code}"
                );
            } else if code.starts_with("WORKER_") {
                assert!(
                    text.contains("工作端 Codex")
                        && !text.contains("验收端")
                        && !text.contains("Pi"),
                    "{code}"
                );
            } else if code != "ROUTE_CHANGED" {
                assert!(
                    text.contains("验收端 Pi") && text.contains("工作端 Codex"),
                    "{code}"
                );
            }
        }
    }

    #[test]
    fn rejects_unknown_non_exact_and_echoes_nothing() {
        for unknown in [
            "",
            " ",
            "PI_PROTOCOL",
            "ROUTE",
            "UNKNOWN",
            "PI_ENDPOINT ",
            " PI_ENDPOINT",
        ] {
            assert_eq!(route_hint(unknown), None, "{unknown:?}");
        }
        for (code, _, _) in CASES {
            for bad in [
                format!("{code}_EXTRA"),
                format!("EXTRA_{code}"),
                format!("{code} "),
                code.to_ascii_lowercase(),
                format!("{code}{code}"),
            ] {
                assert_eq!(route_hint(&bad), None, "{bad:?}");
            }
            let text = hint(code);
            for (other, _, _) in CASES {
                assert!(!text.contains(other), "{code} echoes {other}");
            }
            assert!(
                !text.contains(['/', '\\', '\n']),
                "{code} leaks path or newline"
            );
            assert!(
                !text.chars().any(char::is_control),
                "{code} leaks control char"
            );
            assert!(
                !text.to_ascii_lowercase().contains("retry") && !text.contains("重试"),
                "{code} leaks retry"
            );
        }
    }
}
