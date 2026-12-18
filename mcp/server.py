"""Gex Echo core + UI/UE thinking + per-project UI plugins over MCP stdio."""
import hashlib
import json
import ntpath
import os
import re
import tempfile
from pathlib import Path, PureWindowsPath

from filelock import FileLock
from mcp.server.fastmcp import FastMCP
from mcp.types import ToolAnnotations

from evolution_store import EvolutionStore
from gate_guard import (
    build_gate_summary,
    parse_checkpoint_state,
    render_checkpoint_with_state,
    strip_state_comments,
    validate_and_advance,
)

HERE = Path(__file__).resolve().parent
WORKSPACES_FILE = HERE / "workspaces.json"
CORE = HERE.parent / "core"
SKILLS = HERE.parent / "skills"
STANDARDS = HERE.parent / "standards"
EVOLUTION = HERE.parent / "evolution"
TEMPLATES = HERE.parent / "templates"
CHECKPOINT = "进度与决策.md"
PROJECT_CARD = "项目认知卡.md"
NEW = "new"
MAX_MARKDOWN_BYTES = 262144
SKIP_SCAN_DIRS = {
    ".git", "node_modules", ".venv", "venv", "dist", "build",
    "target", "__pycache__", ".next", ".nuxt", ".output", "vendor", "coverage",
}
FRONTEND_FRAMEWORKS = {
    "vue": "Vue", "nuxt": "Nuxt", "react": "React", "next": "Next.js",
    "svelte": "Svelte", "@angular/core": "Angular", "solid-js": "Solid",
}
UI_LIBRARIES = {
    "element-plus": "Element Plus", "element-ui": "Element UI",
    "antd": "Ant Design", "ant-design-vue": "Ant Design Vue",
    "@arco-design/web-vue": "Arco Design Vue", "@arco-design/web-react": "Arco Design React",
    "naive-ui": "Naive UI", "vuetify": "Vuetify",
    "@radix-ui/react-dialog": "Radix / shadcn", "class-variance-authority": "shadcn/ui (CVA)",
    "@mui/material": "MUI", "@chakra-ui/react": "Chakra UI",
    "tailwindcss": "Tailwind CSS", "unocss": "UnoCSS", "typescript": "TypeScript",
}
BACKEND_MANIFESTS = {
    "pom.xml": "Maven/Java", "build.gradle": "Gradle/JVM", "build.gradle.kts": "Gradle/JVM",
    "pyproject.toml": "Python", "requirements.txt": "Python",
    "go.mod": "Go", "Cargo.toml": "Rust",
}
TOKEN_FILE_RE = re.compile(
    r"(tokens?\.(css|scss|less|json)|variables?\.(css|scss|less)|theme\.(css|scss|ts|js)|"
    r"tailwind\.config\.\w+|uno\.config\.\w+)$",
    re.IGNORECASE,
)
READ = ToolAnnotations(readOnlyHint=True, openWorldHint=False)
mcp = FastMCP("gex-echo", instructions=(
    "Gex Echo服务：接需求或继续时先调用 open_work 读取通用思维内核、项目认知卡、断点与当前关卡锁（workflow_gate）；"
    "若接入全新项目，先读取 read_skill('project-onboarding') 并调用 init_project(commit=False) 探测骨架，经用户确认后再 commit=True 落盘。"
    "完整通道拆为 4 个硬停审核关（1 需求分析与方案落点 → 2 页面设计与结构骨架 → 3 功能地图与可交互原型 → 4 PRD 与交付包），"
    "快速通道拆为 2 个硬停审核关（1 改动范围与存量基线 → 2 局部原型与薄 PRD 终审）。"
    "单轮只推进当前关：完成后必须调用 save_progress 将本关写为「待拍板」，收到 hard_stop=True 后立刻停下交用户审核；"
    "严禁连续跨关，严禁用测试模拟或自审通过顶替用户批准原话。"
    "按阶段调用 read_skill 读取通用工作流技能；进入页面设计与原型阶段起，结合 read_standard（泛用 UI/UE 设计思路）"
    "与 read_project_plugin（当前项目专属 UI 样式、组件库、源码与原型插件）合成输出。"
    "需求正式签发后才可用 propose_evolution 提交通用层候选；apply_evolution 与 rollback_evolution 仅在用户对当前版本明确批准后调用。"
))


def load_config():
    target = WORKSPACES_FILE if WORKSPACES_FILE.exists() else HERE / "workspaces.example.json"
    return json.loads(target.read_text(encoding="utf-8-sig"))


def registry_path(value):
    return (HERE / Path(value).expanduser()).resolve()


def portable_registry_root(project_root):
    try:
        return Path(os.path.relpath(project_root, HERE)).as_posix()
    except ValueError:
        return project_root.as_posix()


def confined(base, path):
    resolved = path.resolve()
    if not resolved.is_relative_to(base.resolve()):
        raise ValueError("路径超出已登记范围。")
    return resolved


def atomic_write_bytes(path: Path, data: bytes):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".pm-", suffix=".tmp")
    try:
        with os.fdopen(fd, "wb") as file:
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        os.replace(tmp, path)
    finally:
        Path(tmp).unlink(missing_ok=True)


def read_doc(path):
    return {"path": str(path), "text": path.read_text(encoding="utf-8-sig")}


def project_entry(name, cfg=None):
    cfg = cfg or load_config()
    for key, spec in cfg["projects"].items():
        if name.strip().casefold() in {key.casefold(), *(a.casefold() for a in spec.get("aliases", []))}:
            project = registry_path(spec["root"])
            return key, project, confined(project, project / spec["demands"]), spec
    known = "、".join(cfg["projects"]) or "暂无"
    raise ValueError(
        f"项目「{name.strip()}」尚未登记（当前已登记：{known}）。"
        "若是接入新项目，请调用 read_skill('project-onboarding') 并执行 init_project(project, root, commit=False) 探测初始化。"
    )


def _is_reserved_name(name):
    # Keep Windows device names out of shared workspaces on every host.
    if hasattr(ntpath, "isreserved"):
        return ntpath.isreserved(name)
    return name.endswith((" ", ".")) or PureWindowsPath(name).is_reserved()


def validated_id(raw):
    parts = raw.strip().replace("\\", "/").split("/")
    if any(not p or p in {".", ".."} or p.rstrip(" .") != p
           or re.search(r'[<>:"|?*\x00-\x1f]', p) or _is_reserved_name(p) for p in parts):
        raise ValueError("请使用合法的相对目录或名称。")
    return "/".join(parts)


def validated_project_key(raw):
    key = raw.strip()
    if (not key or len(key) > 64 or key in {".", ".."}
            or re.search(r'[/\\<>:"|?*\x00-\x1f]', key) or _is_reserved_name(key)):
        raise ValueError("请使用不含路径分隔符或特殊控制字符的项目名称（1–64 字符）。")
    return key


def normalize_ui_plugin(raw_plugin):
    if raw_plugin is None:
        return None
    if not isinstance(raw_plugin, dict):
        raise ValueError("ui_plugin 须为对象或留空。")
    if not raw_plugin:
        return {}
    allowed = {"summary", "skills", "assets", "source_roots"}
    extra = set(raw_plugin) - allowed
    if extra:
        raise ValueError("ui_plugin 仅支持字段：" + "、".join(sorted(allowed)))
    summary = str(raw_plugin.get("summary", "")).strip()
    skills = [str(s).strip() for s in raw_plugin.get("skills", []) if str(s).strip()]
    raw_assets = raw_plugin.get("assets", {})
    if not isinstance(raw_assets, dict):
        raise ValueError("ui_plugin.assets 须为键值映射。")
    assets = {}
    for k, v in raw_assets.items():
        ak, av = str(k).strip(), str(v).strip().replace("\\", "/")
        if not ak or not av or "\x00" in av:
            raise ValueError("ui_plugin.assets 含有空键或非法路径。")
        assets[ak] = av
    roots = []
    for item in raw_plugin.get("source_roots", []):
        rv = str(item).strip().replace("\\", "/")
        if not rv or "\x00" in rv:
            raise ValueError("ui_plugin.source_roots 含有非法路径。")
        roots.append(rv)
    return {"summary": summary, "skills": skills, "assets": assets, "source_roots": roots}


def inspect_project_dir(project_root: Path) -> tuple[dict, dict | None]:
    if not project_root.is_dir():
        return {
            "tier": "zero_material",
            "frameworks": [],
            "ui_libraries": [],
            "backend_stacks": [],
            "token_files": [],
            "source_roots": [],
            "doc_entrypoints": [],
            "existing_project_card": False,
        }, None

    frameworks, ui_libs, backends = set(), set(), set()
    token_files, source_roots, doc_files = [], [], []
    visited = 0
    max_depth = 4

    for current, dirs, files in os.walk(project_root):
        rel_dir = Path(current).resolve().relative_to(project_root.resolve())
        depth = len(rel_dir.parts)
        dirs[:] = sorted(d for d in dirs if d not in SKIP_SCAN_DIRS and not d.startswith("."))
        if depth >= max_depth:
            dirs[:] = []
        rel_posix = rel_dir.as_posix()
        if rel_posix != "." and (
            rel_posix.endswith(("src/components", "src/views", "src/pages"))
            or rel_posix in {"components", "views", "pages"}
        ):
            source_roots.append(rel_posix)

        for fname in sorted(files):
            visited += 1
            if visited > 600:
                break
            fpath = Path(current) / fname
            frel = fpath.resolve().relative_to(project_root.resolve()).as_posix()
            if fname == "package.json" and depth <= 3:
                try:
                    pkg = json.loads(fpath.read_text(encoding="utf-8-sig"))
                    deps = {**(pkg.get("dependencies") or {}), **(pkg.get("devDependencies") or {})}
                    for dep, label in FRONTEND_FRAMEWORKS.items():
                        if dep in deps:
                            frameworks.add(label)
                    for dep, label in UI_LIBRARIES.items():
                        if dep in deps:
                            ui_libs.add(label)
                except (OSError, json.JSONDecodeError, AttributeError):
                    pass
            elif fname in BACKEND_MANIFESTS and depth <= 3:
                backends.add(BACKEND_MANIFESTS[fname])
            if TOKEN_FILE_RE.search(fname) and len(token_files) < 8:
                token_files.append(frel)
            if fname.lower().endswith((".md", ".mdx")) and depth <= 2 and len(doc_files) < 15:
                doc_files.append(frel)
        if visited > 600:
            break

    has_code = bool(frameworks or ui_libs or backends or source_roots)
    has_docs = bool(doc_files)
    if has_code and has_docs:
        tier = "source_and_docs"
    elif has_code:
        tier = "source_only"
    elif has_docs:
        tier = "docs_only"
    else:
        tier = "zero_material"

    suggested_plugin = None
    if frameworks or ui_libs or token_files or source_roots:
        stack_parts = [*sorted(frameworks), *sorted(ui_libs)]
        stack_desc = " + ".join(stack_parts) if stack_parts else "本地前端工程"
        assets = {"plugin-spec": "UI插件说明.md"}
        if token_files:
            assets["design-tokens"] = token_files[0]
        suggested_plugin = {
            "summary": f"{stack_desc}，结合项目专属令牌与组件源码输出原型",
            "skills": [],
            "assets": assets,
            "source_roots": source_roots[:4],
        }

    return {
        "tier": tier,
        "frameworks": sorted(frameworks),
        "ui_libraries": sorted(ui_libs),
        "backend_stacks": sorted(backends),
        "token_files": token_files,
        "source_roots": source_roots[:6],
        "doc_entrypoints": doc_files,
        "existing_project_card": (project_root / PROJECT_CARD).is_file(),
    }, suggested_plugin


def checkpoints(base):
    if not base.is_dir():
        raise ValueError("登记的需求目录尚不可用。")
    rows = []
    for path in sorted(base.rglob(CHECKPOINT)):
        if not path.resolve().is_relative_to(base) or not path.is_file():
            continue
        with path.open(encoding="utf-8-sig") as file:
            title = file.readline(1200).strip().lstrip("# ").removeprefix("进度与决策").lstrip(" ·—-：:")
        rows.append((path.parent.relative_to(base).as_posix(), title))
    return rows


def stamp(data):
    return hashlib.sha256(data).hexdigest()


def skill_paths(cfg=None, project_spec=None, include_all_project_skills=False):
    cfg = cfg or load_config()
    standard = registry_path(cfg["workflow_skills"])
    paths = {p.parent.name: p for p in sorted(standard.glob("*/SKILL.md"))
             if p.resolve().is_relative_to(standard)}
    library = registry_path(cfg["magpie_skills"])
    names = list(cfg.get("global_skills", cfg.get("library_names", [])))
    if project_spec:
        names.extend(project_spec.get("ui_plugin", {}).get("skills", []))
    elif include_all_project_skills:
        for spec in cfg["projects"].values():
            names.extend(spec.get("ui_plugin", {}).get("skills", []))
    for name in names:
        candidate = library / name / "SKILL.md"
        if candidate.is_file():
            paths.setdefault(name, candidate)
    return paths


def standard_paths():
    if not STANDARDS.is_dir():
        return {}
    rows = {}
    for path in sorted(STANDARDS.glob("*.md")):
        if path.name.lower() == "readme.md" or not path.resolve().is_relative_to(STANDARDS.resolve()):
            continue
        with path.open(encoding="utf-8-sig") as file:
            title = file.readline(1200).strip().lstrip("# ").strip()
        rows[path.stem] = (path, title)
    return rows


def resolve_ui_plugin(project_root, spec):
    plugin = spec.get("ui_plugin")
    if not plugin:
        return None
    assets = {}
    for key, rel in plugin.get("assets", {}).items():
        target = (project_root / rel).resolve()
        if target.is_file():
            assets[key] = target
    roots = [str((project_root / rel).resolve()) for rel in plugin.get("source_roots", [])
             if (project_root / rel).resolve().is_dir()]
    return {
        "summary": plugin.get("summary", ""),
        "skills": list(plugin.get("skills", [])),
        "assets": assets,
        "source_roots": roots,
    }


@mcp.tool(annotations=READ)
def open_work(project: str = "", task: str = "") -> dict:
    """Gex Echo接需求或跨会话继续。返回通用思维内核、泛用 UI/UE 规范索引、目标项目认知卡、项目专属 UI 插件摘要与需求断点。"""
    cfg = load_config()
    if not project.strip():
        return {
            "projects": list(cfg["projects"]),
            "next": "已有项目请传入项目名和需求名调用 open_work；接入新项目请先调用 read_skill('project-onboarding') 与 init_project(commit=False)。",
        }
    key, project_root, base, spec = project_entry(project, cfg)
    known = checkpoints(base)
    card = project_root / PROJECT_CARD
    resolved_plugin = resolve_ui_plugin(project_root, spec)
    plugin_view = ({
        "summary": resolved_plugin["summary"],
        "skills": resolved_plugin["skills"],
        "assets": list(resolved_plugin["assets"]),
        "source_roots": resolved_plugin["source_roots"],
    } if resolved_plugin else {
        "summary": "未配置项目 UI 插件，原型阶段默认采用泛用中性 B 端样式（后续可随时通过 init_project 懒挂载 ui_plugin）。",
        "template": str(TEMPLATES / "项目UI插件.template.md"),
    })
    result = {"project": key, "core": [read_doc(CORE / name) for name in
              ("主控工作模式规范.md", "产品分析框架.md")],
              "project_card": read_doc(card) if card.is_file() else None,
              "ui_plugin": plugin_view,
              "available_skills": list(skill_paths(cfg, project_spec=spec)),
              "available_standards": {k: title for k, (_, title) in standard_paths().items()}}
    if not card.is_file():
        result["project_card_template"] = read_doc(TEMPLATES / "项目认知卡.template.md")
    if not task.strip():
        result["tasks"] = dict(known)
        return result
    query = validated_id(task)
    exact = [k for k, title in known if query.casefold() in (k.casefold(), title.casefold())]
    matches = exact or [k for k, title in known if query.casefold() in (k + " " + title).casefold()]
    if len(matches) > 1:
        result["choose_task"] = matches
        return result
    task_id = matches[0] if matches else query
    path = confined(base, base / task_id / CHECKPOINT)
    data = path.read_bytes() if path.is_file() else None
    checkpoint_text = data.decode("utf-8-sig") if data is not None else None
    gate_state = parse_checkpoint_state(checkpoint_text)
    result["task"] = {
        "id": task_id,
        "path": str(path),
        "revision": stamp(data) if data is not None else NEW,
        "checkpoint": checkpoint_text,
        "workflow_gate": build_gate_summary(gate_state),
    }
    if data is None:
        result["new_task_template"] = read_doc(TEMPLATES / "进度与决策.template.md")
        result["existing_tasks"] = dict(known)
    return result


@mcp.tool(annotations=ToolAnnotations(readOnlyHint=False, destructiveHint=False, openWorldHint=False))
def init_project(
    project: str,
    root: str = "",
    demands: str = "需求文档",
    aliases: list[str] | None = None,
    commit: bool = False,
    project_card_markdown: str = "",
    ui_plugin: dict | None = None,
    ui_plugin_markdown: str = "",
    overwrite_existing: bool = False,
) -> dict:
    """新项目冷启动探测与原子初始化（亦用于给已登记项目懒挂载 UI 插件）。默认 commit=False 仅做目录/技术栈探测并返回模板，不写盘；经用户确认草稿后传 commit=True 原子落盘并热生效。"""
    req_key = validated_project_key(project)
    clean_aliases = [validated_project_key(a) for a in (aliases or []) if str(a).strip()]
    if len(project_card_markdown.encode("utf-8")) > MAX_MARKDOWN_BYTES:
        raise ValueError("项目认知卡正文过长。")
    if len(ui_plugin_markdown.encode("utf-8")) > MAX_MARKDOWN_BYTES:
        raise ValueError("项目 UI 插件说明正文过长。")
    norm_plugin = normalize_ui_plugin(ui_plugin)

    def resolve_against_config(cfg):
        canonical = req_key
        existing_spec = None
        for k, spec in cfg["projects"].items():
            other_names = {k.casefold(), *(a.casefold() for a in spec.get("aliases", []))}
            if req_key.casefold() == k.casefold():
                canonical = k
                existing_spec = spec
                continue
            if req_key.casefold() in other_names:
                raise ValueError(f"项目标识「{req_key}」与已登记项目「{k}」或其别名冲突。")
            overlap = {a for a in clean_aliases if a.casefold() in other_names}
            if overlap:
                raise ValueError(f"别名 {sorted(overlap)} 与已登记项目「{k}」冲突。")
        eff_root = root.strip() or (existing_spec["root"] if existing_spec else "")
        if not eff_root:
            raise ValueError("首次接入新项目时请提供项目根目录 root。")
        proj_root = registry_path(eff_root)
        if proj_root == proj_root.parent or proj_root.is_relative_to(HERE.parent.resolve()):
            raise ValueError("项目根目录不能指向磁盘根或 gex-echo 自身内部。")
        eff_demands = (
            existing_spec["demands"]
            if existing_spec and demands == "需求文档" and not overwrite_existing
            else demands
        )
        dem_rel = validated_id(eff_demands)
        dem_dir = confined(proj_root, proj_root / dem_rel)
        return canonical, existing_spec, proj_root, dem_rel, dem_dir

    if not commit:
        cfg = load_config()
        canonical, existing_spec, proj_root, dem_rel, dem_dir = resolve_against_config(cfg)
        detected, suggested_plugin = inspect_project_dir(proj_root)
        return {
            "committed": False,
            "already_registered": existing_spec is not None,
            "project": canonical,
            "resolved_root": str(proj_root),
            "registry_root": portable_registry_root(proj_root),
            "demands": dem_rel,
            "demands_dir": str(dem_dir),
            "root_exists": proj_root.is_dir(),
            "detected": detected,
            "suggested_ui_plugin": suggested_plugin,
            "templates": {
                "project_card": read_doc(TEMPLATES / "项目认知卡.template.md"),
                "ui_plugin": read_doc(TEMPLATES / "项目UI插件.template.md"),
            },
            "next": (
                "请结合 read_skill('project-onboarding') 按 detected.tier 整理《项目认知卡》与可选《项目UI插件》草稿，"
                "展示给用户确认后，传入 commit=True（更新已有项目时加传 overwrite_existing=True）正式落盘。"
            ),
        }

    lockdir = HERE / ".locks"
    lockdir.mkdir(exist_ok=True)
    with FileLock(str(lockdir / "workspaces.lock"), timeout=8):
        cfg = load_config()
        canonical, existing_spec, proj_root, dem_rel, dem_dir = resolve_against_config(cfg)
        if existing_spec is not None and not overwrite_existing:
            raise ValueError(f"项目「{canonical}」已登记；如需更新配置或补挂 UI 插件，请传入 overwrite_existing=True。")

        card_path = confined(proj_root, proj_root / PROJECT_CARD)
        if project_card_markdown.strip() and card_path.is_file() and not overwrite_existing:
            raise ValueError("项目认知卡.md 已存在；如需覆盖请传入 overwrite_existing=True。")

        plugin_to_save = norm_plugin
        spec_path = None
        if ui_plugin_markdown.strip():
            if plugin_to_save is None:
                plugin_to_save = {"summary": "", "skills": [], "assets": {"plugin-spec": "UI插件说明.md"}, "source_roots": []}
            elif not plugin_to_save:
                plugin_to_save = {"summary": "", "skills": [], "assets": {"plugin-spec": "UI插件说明.md"}, "source_roots": []}
            else:
                plugin_to_save.setdefault("assets", {})
                plugin_to_save["assets"].setdefault("plugin-spec", "UI插件说明.md")
            spec_path = confined(proj_root, proj_root / validated_id(plugin_to_save["assets"]["plugin-spec"]))
            if spec_path.is_file() and not overwrite_existing:
                raise ValueError(f"{spec_path.name} 已存在；如需覆盖请传入 overwrite_existing=True。")

        proj_root.mkdir(parents=True, exist_ok=True)
        dem_dir.mkdir(parents=True, exist_ok=True)
        written_files = []

        if project_card_markdown.strip():
            atomic_write_bytes(card_path, project_card_markdown.encode("utf-8"))
            written_files.append(str(card_path))
        elif not card_path.is_file():
            tmpl_text = (TEMPLATES / "项目认知卡.template.md").read_text(encoding="utf-8-sig")
            default_card = tmpl_text.replace("〈项目名称〉", canonical)
            atomic_write_bytes(card_path, default_card.encode("utf-8"))
            written_files.append(str(card_path))

        if spec_path is not None:
            atomic_write_bytes(spec_path, ui_plugin_markdown.encode("utf-8"))
            written_files.append(str(spec_path))

        final_aliases = clean_aliases if aliases is not None else list((existing_spec or {}).get("aliases", []))
        entry = {
            "root": portable_registry_root(proj_root),
            "demands": dem_rel,
            "aliases": final_aliases,
        }
        if plugin_to_save is not None:
            if plugin_to_save:
                entry["ui_plugin"] = plugin_to_save
        elif existing_spec and "ui_plugin" in existing_spec:
            entry["ui_plugin"] = existing_spec["ui_plugin"]

        cfg["projects"][canonical] = entry
        serialized = (json.dumps(cfg, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
        atomic_write_bytes(WORKSPACES_FILE, serialized)

    return {
        "committed": True,
        "project": canonical,
        "root": str(proj_root),
        "demands_dir": str(dem_dir),
        "project_card": str(card_path),
        "ui_plugin_configured": "ui_plugin" in entry,
        "written_files": written_files,
        "next": f"项目「{canonical}」已登记并热生效，可直接调用 open_work('{canonical}', '<需求名>') 开展需求工作。",
    }


@mcp.tool(annotations=READ)
def read_skill(name: str, reference: str = "", project: str = "") -> dict:
    """读取泛用工作流技能、全局技能，或当前项目 ui_plugin 挂载的专属构建技能；需要附带参考时传入返回的 references 项。"""
    cfg = load_config()
    spec = project_entry(project, cfg)[3] if project.strip() else None
    skills = skill_paths(cfg, project_spec=spec, include_all_project_skills=not bool(project.strip()))
    if name not in skills:
        raise ValueError("可选技能：" + "、".join(skills))
    root = skills[name].parent
    refs = {p.relative_to(root).as_posix(): p for p in (root / "references").rglob("*.md")
            if p.resolve().is_relative_to(root.resolve())}
    if reference and reference not in refs:
        raise ValueError("请用此技能返回的 references 之一。")
    return {**read_doc(refs[reference] if reference else skills[name]), "references": sorted(refs)}


@mcp.tool(annotations=READ)
def read_standard(name: str = "") -> dict:
    """按需读取泛用 UI/UE 设计思路模块（第二关页面设计、第三关画原型、第四关写 PRD 页面说明或独立走查时调用；第一关需求诊断不加载）。不传 name 时列出可选模块。"""
    items = standard_paths()
    if not name.strip():
        return {"standards": {k: title for k, (_, title) in items.items()}}
    key = Path(name.strip()).stem
    if key not in items:
        raise ValueError("可选设计规范：" + "、".join(items))
    path, title = items[key]
    return {"name": key, "title": title, **read_doc(path)}


@mcp.tool(annotations=READ)
def read_project_plugin(project: str, asset: str = "") -> dict:
    """读取目标项目挂载的专属 UI/原型插件（设计令牌、组件文档、源码目录与项目界面约定）。不传 asset 时返回插件概览及默认 plugin-spec。"""
    key, project_root, _, spec = project_entry(project)
    resolved = resolve_ui_plugin(project_root, spec)
    if not resolved:
        return {
            "project": key,
            "configured": False,
            "fallback": "该项目尚未挂载专属 UI 插件，请按 read_standard 的泛用 UI/UE 思路生成干净中性的交互原型。",
            "template": read_doc(TEMPLATES / "项目UI插件.template.md"),
        }
    if not asset.strip():
        out = {
            "project": key,
            "configured": True,
            "summary": resolved["summary"],
            "skills": resolved["skills"],
            "available_assets": {k: str(p) for k, p in resolved["assets"].items()},
            "source_roots": resolved["source_roots"],
        }
        if "plugin-spec" in resolved["assets"]:
            out["plugin_spec"] = read_doc(resolved["assets"]["plugin-spec"])
        return out
    asset_key = asset.strip()
    if asset_key not in resolved["assets"]:
        raise ValueError("该项目可选插件资产：" + "、".join(resolved["assets"]))
    return {"project": key, "asset": asset_key, **read_doc(resolved["assets"][asset_key])}


@mcp.tool(annotations=ToolAnnotations(readOnlyHint=False, destructiveHint=False, openWorldHint=False))
def propose_evolution(
    project: str,
    task: str,
    layer: str,
    target: str,
    title: str,
    signal: str,
    action: str,
    applicability: str,
    counterexample: str,
    verification: str,
    user_quote: str,
    signoff_quote: str,
    proposed_content: str,
    independent_cases: list[str] | None = None,
    before_example: str = "",
    after_example: str = "",
    regression_notes: str = "",
    allow_new: bool = False,
) -> dict:
    """仅在需求已确认签发后提交通用层进化候选。只写 evolution/ledger.json，不改 core/skills/standards；证据不足会标记 blocked。新增外围工具技能可设 allow_new=True 登记草案，但未封装实测前不能合入。提出后向用户展示候选 ID、diff 与门槛检查，等待独立批准。"""
    _, _, base, _ = project_entry(project)
    task_id = validated_id(task)
    checkpoint_path = confined(base, base / task_id / CHECKPOINT)
    if not checkpoint_path.is_file():
        raise ValueError("找不到该需求的进度与决策.md，请先登记真实批注与签发记录。")
    checkpoint_bytes = checkpoint_path.read_bytes()
    return EvolutionStore(CORE, SKILLS, STANDARDS, EVOLUTION).propose(
        checkpoint_path, checkpoint_bytes.decode("utf-8-sig"), project, task_id,
        layer, target, title, signal, action, applicability, counterexample, verification,
        user_quote, signoff_quote, proposed_content, independent_cases,
        before_example, after_example, regression_notes, allow_new,
    )


@mcp.tool(annotations=READ)
def list_evolution(candidate_id: str = "", include_content: bool = False) -> dict:
    """查看进化候选、门槛检查、diff、版本与变更历史。用户审阅时读取；include_content 仅在需要看完整候选正文时开启。"""
    return EvolutionStore(CORE, SKILLS, STANDARDS, EVOLUTION).list(candidate_id, include_content)


@mcp.tool(annotations=ToolAnnotations(readOnlyHint=False, destructiveHint=False, openWorldHint=False))
def apply_evolution(candidate_id: str, expected_revision: str, approval_quote: str) -> dict:
    """把用户已明确批准的 ready_for_approval 候选合入通用层。必须附用户对本次候选修改的独立批准原话；不能复用需求签发原话。自动备份旧版本并记录审计。"""
    return EvolutionStore(CORE, SKILLS, STANDARDS, EVOLUTION).apply(candidate_id, expected_revision, approval_quote)


@mcp.tool(annotations=ToolAnnotations(readOnlyHint=False, destructiveHint=True, openWorldHint=False))
def rollback_evolution(change_id: str, expected_revision: str, approval_quote: str) -> dict:
    """按用户明确批准回滚一次 apply 进化变更，恢复合入前备份；目标已有后续版本或后续变更时拒绝覆盖。"""
    return EvolutionStore(CORE, SKILLS, STANDARDS, EVOLUTION).rollback(change_id, expected_revision, approval_quote)


@mcp.tool(annotations=ToolAnnotations(readOnlyHint=False, destructiveHint=True, openWorldHint=False))
def save_progress(
    project: str,
    task_id: str,
    expected_revision: str,
    markdown: str,
    track: str,
    gate: int,
    status: str,
    approval_quote: str = "",
    reopen_reason: str = "",
    waiver_quote: str = "",
) -> dict:
    """按关卡硬停锁原子保存完整需求断点。完整通道 4 关（1 需求分析与方案落点 / 2 页面设计与结构骨架 / 3 功能地图与可交互原型 / 4 PRD 与交付包），快速通道 2 关（1 改动范围与存量页面基线确认 / 2 局部原型与薄 PRD 终审签发）。严禁跳关、严禁测试模拟或自审代签；每关提交「待拍板」返回 hard_stop=True 后必须立刻停止本轮交用户审核，收到用户真实批准原话后携 approval_quote 推进下一关。"""
    _, _, base, _ = project_entry(project)
    if not base.is_dir():
        raise ValueError("已登记的需求目录不可用。")
    task_id = validated_id(task_id)
    path = confined(base, base / task_id / CHECKPOINT)
    clean_md = strip_state_comments(markdown)
    if not clean_md.strip() or len(clean_md.encode("utf-8")) > MAX_MARKDOWN_BYTES:
        raise ValueError("进度正文为空或过长。")
    if expected_revision != NEW and not re.fullmatch("[0-9a-f]{64}", expected_revision):
        raise ValueError("请先读取当前断点版本。")
    lockdir = HERE / ".locks"
    lockdir.mkdir(exist_ok=True)
    key = stamp(os.path.normcase(str(path)).encode("utf-8"))
    with FileLock(str(lockdir / (key + ".lock")), timeout=8):
        current_bytes = path.read_bytes() if path.is_file() else None
        current = stamp(current_bytes) if current_bytes is not None else NEW
        if current != expected_revision:
            return {"saved": False, "reason": "版本已变化，请重新读取并合并。", "current_revision": current}
        prev_state = parse_checkpoint_state(current_bytes.decode("utf-8-sig")) if current_bytes is not None else None
        new_state, hard_stop, next_instruction = validate_and_advance(
            prev_state,
            clean_md,
            track=track,
            gate=gate,
            status=status,
            approval_quote=approval_quote,
            reopen_reason=reopen_reason,
            waiver_quote=waiver_quote,
        )
        final_text = render_checkpoint_with_state(clean_md, new_state)
        data = final_text.encode("utf-8")
        if len(data) > MAX_MARKDOWN_BYTES:
            raise ValueError("进度正文含关卡元数据后超过上限。")
        atomic_write_bytes(path, data)
    return {
        "saved": True,
        "id": task_id,
        "revision": stamp(data),
        "path": str(path),
        "hard_stop": hard_stop,
        "must_stop_now": hard_stop,
        "workflow_gate": build_gate_summary(new_state),
        "next_instruction": next_instruction,
    }


if __name__ == "__main__":
    mcp.run(transport="stdio")
