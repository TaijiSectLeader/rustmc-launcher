//! 启动失败诊断：把原始日志里的常见错误翻译成用户能看懂的结论。
//!
//! 目标不是覆盖所有崩溃，而是尽量用一句人话告诉玩家「问题出在哪」：
//! 例如 Java 版本不对、内存设置不合适、缺少前置、某个模组 Mixin 注入失败、
//! 图形驱动异常、账号登录失效等；原始日志只作为折叠的诊断依据保留。

use std::fs;
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    /// 一句话结论（人话，尽量指出具体原因或模组名）。
    pub summary: String,
    /// 严重程度：error / warning。
    pub severity: String,
    /// 命中规则标识，便于前端展示对应的修复入口。
    pub rule: String,
    /// 从日志里摘出的证据行（已去重、截断）。
    pub evidence: Vec<String>,
    /// 下一步建议。
    pub suggestions: Vec<String>,
}

impl Diagnosis {
    fn new(rule: &str, summary: &str, suggestions: &[&str]) -> Self {
        Self {
            summary: summary.into(),
            severity: "error".into(),
            rule: rule.into(),
            evidence: Vec::new(),
            suggestions: suggestions.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn with_suggestions(rule: &str, summary: &str, suggestions: Vec<String>) -> Self {
        Self {
            summary: summary.into(),
            severity: "error".into(),
            rule: rule.into(),
            evidence: Vec::new(),
            suggestions,
        }
    }
}

/// 诊断时附带的上下文：目标版本要求的 Java 版本、本次实际使用的 Java 版本。
#[derive(Debug, Clone, Default)]
pub struct DiagnoseContext {
    pub required_java: Option<u32>,
    pub current_java: Option<u32>,
}

/// 读取实例日志尾部；优先 `logs/latest.log`，没有再看最新的崩溃报告。
/// 只读最后 96KB，避免大日志把内存吃满。
pub fn read_log_tail(run_dir: &Path) -> String {
    let latest = run_dir.join("logs").join("latest.log");
    if let Ok(text) = read_tail(&latest) {
        return text;
    }
    let crash_dir = run_dir.join("crash-reports");
    let Ok(entries) = fs::read_dir(&crash_dir) else {
        return String::new();
    };
    let mut files: Vec<_> = entries.flatten().filter(|e| e.path().is_file()).collect();
    files.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
    files
        .last()
        .and_then(|e| read_tail(&e.path()).ok())
        .unwrap_or_default()
}

fn read_tail(path: &Path) -> Result<String, std::io::Error> {
    let bytes = fs::read(path)?;
    let start = bytes.len().saturating_sub(96 * 1024);
    Ok(String::from_utf8_lossy(&bytes[start..]).into_owned())
}

fn clip_chars(text: &str, max: usize) -> String {
    let total = text.chars().count();
    let clipped: String = text.chars().take(max).collect();
    if total > max {
        format!("{clipped}…")
    } else {
        clipped
    }
}

/// 把常见日志行前面的 `[时间] [线程/级别] [模块]` 前缀去掉。
fn simplify_line(line: &str) -> String {
    let mut s = line.trim();
    for _ in 0..3 {
        if !s.starts_with('[') {
            break;
        }
        if let Some(end) = s.find(']') {
            s = s[end + 1..].trim_start();
        } else {
            break;
        }
    }
    clip_chars(s.trim(), 170)
}

/// 从日志尾部提取去重后的证据行。
fn evidence(lines: &[&str], needles: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for line in lines {
        let lower = line.to_lowercase();
        if needles.iter().any(|n| lower.contains(n)) {
            let trimmed = line.trim();
            let clipped: String = trimmed.chars().take(240).collect();
            if !clipped.is_empty() && !out.contains(&clipped) {
                out.push(clipped);
            }
            if out.len() >= 6 {
                break;
            }
        }
    }
    out
}

/// 按日志顺序找第一条包含关键字的行，并简化成一句可读文本。
fn first_matching_line(lines: &[&str], needles: &[&str]) -> Option<String> {
    lines.iter().find_map(|line| {
        let lower = line.to_lowercase();
        if needles.iter().any(|n| lower.contains(n)) {
            let simplified = simplify_line(line);
            (!simplified.is_empty()).then_some(simplified)
        } else {
            None
        }
    })
}

/// 找最可疑的一行：优先 `Caused by:` / 异常 / ERROR / FATAL，从日志末尾往前找，
/// 因为真正原因通常出现在崩溃前的最后几行。
fn most_suspicious_line(lines: &[&str]) -> Option<String> {
    let groups: [&[&str]; 3] = [
        &["caused by:", "exception", "error", "fatal", "crash"],
        &["failed", "unable to", "could not", "missing", "invalid"],
        &["warn"],
    ];
    for group in groups {
        for line in lines.iter().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if group.iter().any(|n| lower.contains(n)) {
                let simplified = simplify_line(trimmed);
                if !simplified.is_empty() {
                    return Some(simplified);
                }
            }
        }
    }
    lines
        .iter()
        .rev()
        .map(|l| simplify_line(l))
        .find(|s| !s.is_empty())
}

/// 取某个关键字后面的第一个 token（用于从日志里抽模组 ID / 文件名）。
fn token_after_key(line: &str, key: &str) -> Option<String> {
    let lower = line.to_lowercase();
    let key_lower = key.to_lowercase();
    let idx = lower.find(&key_lower)?;
    let rest = &line[idx + key.len()..];
    let rest = rest.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, ':' | '\'' | '"' | '=' | '(' | '[')
    });
    let token: String = rest
        .chars()
        .take_while(|c| {
            !c.is_whitespace() && !matches!(c, ',' | ';' | ')' | ']' | '\'' | '"')
        })
        .take(72)
        .collect();
    (!token.is_empty() && token.chars().any(|c| c.is_alphanumeric())).then_some(token)
}

/// 在多行里查某个关键字后面的 token。
fn find_field(lines: &[&str], keys: &[&str]) -> Option<String> {
    for line in lines {
        for key in keys {
            if let Some(token) = token_after_key(line, key) {
                return Some(token);
            }
        }
    }
    None
}

fn rule(log: &str, code: Option<i32>, ctx: &DiagnoseContext) -> Option<Diagnosis> {
    let lower = log.to_lowercase();
    let lines: Vec<&str> = log.lines().collect();
    let required_java = ctx.required_java;

    // 1) JVM 启动参数 / 内存参数直接导致 JVM 起不来。
    if lower.contains("could not reserve enough space")
        || lower.contains("invalid maximum heap size")
        || lower.contains("initial heap size set to a larger value than the maximum heap size")
        || lower.contains("invalid initial heap size")
        || lower.contains("too small initial heap")
    {
        let mut d = Diagnosis::new(
            "memory-config",
            "内存参数设置不合理：JVM 无法按当前「初始内存 / 最大内存」或 -Xmx 参数启动。",
            &[
                "到「实例设置」把最大内存调到合理范围（建议不超过物理内存的 60%–70%），初始内存填 0 或小于最大内存。",
                "如果自定义 JVM 参数里手写了 -Xmx / -Xms，请删除或改成与实例设置一致。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "could not reserve enough space",
                "invalid maximum heap size",
                "initial heap size",
                "invalid initial heap size",
                "too small initial heap",
            ],
        );
        return Some(d);
    }

    if lower.contains("could not create the java virtual machine")
        || lower.contains("error occurred during initialization of vm")
        || lower.contains("unrecognized vm option")
        || lower.contains("unrecognized option")
        || lower.contains("error: could not find or load main class")
    {
        let bad_arg = first_matching_line(
            &lines,
            &["unrecognized vm option", "unrecognized option", "error occurred"],
        );
        let summary = match bad_arg {
            Some(line) => format!("JVM 启动参数有误，Java 虚拟机无法启动：{line}"),
            None => "JVM 启动参数有误，Java 虚拟机无法启动（通常是自定义 JVM 参数或内存设置不兼容）。".into(),
        };
        let mut d = Diagnosis::new(
            "jvm-args",
            &summary,
            &[
                "到「实例设置」或「设置 → JVM 参数」删除不认识的参数（例如当前 Java 不支持的 -XX 选项）。",
                "如果不会写 JVM 参数，留空即可，启动器会自动使用推荐参数。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "could not create the java virtual machine",
                "error occurred during initialization of vm",
                "unrecognized vm option",
                "unrecognized option",
            ],
        );
        return Some(d);
    }

    // 2) Java 版本不匹配。
    if lower.contains("unsupportedclassversionerror")
        || lower.contains("has been compiled by a more recent version of the java runtime")
        || lower.contains("class file version")
    {
        let detail = match (ctx.current_java, required_java) {
            (Some(cur), Some(req)) if cur < req => {
                format!("当前用的是 Java {cur}，这个版本需要 Java {req} 或更高")
            }
            (Some(cur), Some(req)) if cur > req => {
                format!("当前用的是 Java {cur}，偏新了；这个版本建议使用 Java {req}")
            }
            (Some(cur), None) => format!("当前用的 Java {cur} 与这个版本不匹配"),
            (None, Some(req)) => format!("这个版本需要 Java {req}，当前使用的 Java 版本不匹配"),
            _ => "当前 Java 版本太旧或太新".into(),
        };
        let mut tips: Vec<String> = Vec::new();
        if let Some(req) = required_java {
            tips.push(format!(
                "到「Java 下载」页安装 Java {req}，再到「实例设置」里把该实例的 Java 路径设为它。"
            ));
        } else {
            tips.push("到「Java 下载」页安装匹配版本，或到「实例设置」里手动指定 Java 路径。".into());
        }
        tips.push("版本对照：1.16.5 及以下用 Java 8，1.17–1.20.4 用 Java 17，1.20.5+ 用 Java 21。".into());
        let mut d = Diagnosis::with_suggestions(
            "java-version",
            &format!("Java 版本不匹配：{detail}。"),
            tips,
        );
        d.evidence = evidence(
            &lines,
            &[
                "unsupportedclassversionerror",
                "class file version",
                "java runtime",
            ],
        );
        return Some(d);
    }

    // 3) 内存不足。
    if lower.contains("outofmemoryerror")
        || lower.contains("java heap space")
        || lower.contains("gc overhead limit exceeded")
        || lower.contains("metaspace")
        || lower.contains("direct buffer memory")
    {
        let mut d = Diagnosis::new(
            "out-of-memory",
            "游戏内存不足：Java 堆在启动或加载模组时耗尽（OutOfMemoryError）。",
            &[
                "到「实例设置」把最大内存调高一些，但不要超过物理内存的 60%–70%。",
                "减少同时安装的大型模组，或关闭占用高的光影 / 资源包。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "outofmemoryerror",
                "java heap space",
                "gc overhead",
                "metaspace",
                "direct buffer memory",
            ],
        );
        return Some(d);
    }

    // 4) 缺少模组前置（尽量把缺失的 mod id 和请求方写进结论）。
    if lower.contains("missing or unsupported mandatory dependencies")
        || lower.contains("missing dependency")
        || lower.contains("which is missing")
        || lower.contains("requires mod")
        || lower.contains("requires any version of")
        || lower.contains("currently missing")
        || (lower.contains("mod resolution failed")
            && (lower.contains("requires") || lower.contains("mod id:")))
    {
        let mod_id = find_field(&lines, &["mod id:", "modid:", "mod id '", "requires mod "]);
        let requested_by = find_field(&lines, &["requested by:", "required by:"]);
        let summary = match (&requested_by, &mod_id) {
            (Some(req), Some(id)) if req != id => {
                format!("缺少模组前置：{req} 需要 {id}，但 mods 目录里没有找到。")
            }
            (_, Some(id)) => format!("缺少模组前置：mods 目录里没有 {id}（或版本不满足要求）。"),
            _ => "缺少模组前置：某个模组声明了必需的前置，但 mods 目录里没有。".into(),
        };
        let mut d = Diagnosis::new(
            "missing-dependency",
            &summary,
            &[
                "回到「内容管理 → 模组」重新安装提示里缺少的前置，启动器安装模组时会列出必需前置。",
                "检查前置是否被禁用、文件名是否以 .disabled 结尾，或版本是否与当前游戏版本 / 加载器匹配。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "missing or unsupported mandatory",
                "missing dependency",
                "which is missing",
                "requires mod",
                "requires any version",
                "currently missing",
                "mod resolution failed",
                "mod id:",
                "requested by:",
            ],
        );
        return Some(d);
    }

    // 5) 重复模组。
    if lower.contains("duplicate mods") || lower.contains("duplicate mod") {
        let mod_id = find_field(
            &lines,
            &[
                "duplicate mods found for modid",
                "duplicate mods for",
                "duplicate mod",
                "modid",
            ],
        );
        let summary = match mod_id {
            Some(id) => format!("mods 目录里有重复模组：{id} 装了多个版本。"),
            None => "mods 目录里有重复模组：同一个模组存在多个版本。".into(),
        };
        let mut d = Diagnosis::new(
            "duplicate-mod",
            &summary,
            &[
                "到「内容管理 → 模组」删除旧版本，只保留一个与当前游戏版本 / 加载器匹配的文件。",
                "如果使用外部实例，检查是否同时读了版本隔离目录和公共 mods。",
            ],
        );
        d.evidence = evidence(&lines, &["duplicate mod", "duplicate mods"]);
        return Some(d);
    }

    // 6) 模组声明不兼容。
    if lower.contains("incompatible mod set")
        || lower.contains("incompatible mods")
        || lower.contains("is incompatible with")
        || lower.contains("mod incompatibility")
    {
        let mut d = Diagnosis::new(
            "incompatible-mod",
            "模组之间不兼容：有模组明确声明了冲突关系。",
            &[
                "按下面日志证据里的模组名逐个禁用，二分排查是哪两个模组冲突。",
                "优先保留同一整合包 / 同一作者推荐的版本组合。",
            ],
        );
        d.evidence = evidence(&lines, &["incompatible", "conflict"]);
        return Some(d);
    }

    // 7) Mixin 注入失败：模组版本不匹配或两个模组改同一个类。
    if lower.contains("mixin apply failed")
        || lower.contains("mixin apply for mod")
        || lower.contains("mixintransformererror")
        || lower.contains("mixin transformation")
        || lower.contains("critical injection failure")
        || lower.contains("invalidmixin")
        || lower.contains("mixin.injection.throwables")
        || (lower.contains("mixin") && lower.contains("failed"))
    {
        let mod_name = find_field(
            &lines,
            &[
                "mixin apply for mod",
                "from mod ",
                "mixin config ",
                "modid:",
                "mod id:",
            ],
        );
        let summary = match &mod_name {
            Some(name) => format!("模组 Mixin 注入失败：{name} 的注入没有成功，通常是模组与游戏 / 加载器版本不兼容，或和别的模组改了同一个类。"),
            None => "模组 Mixin 注入失败：通常是模组与游戏 / 加载器版本不兼容，或两个模组修改了同一个类。".into(),
        };
        let mut d = Diagnosis::new(
            "mixin-error",
            &summary,
            &[
                "到「内容管理 → 模组」先禁用最近新装或刚更新的模组，再逐个启用排查。",
                "确认该模组支持当前 Minecraft 版本和加载器（Forge / Fabric / NeoForge）版本。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "mixin apply failed",
                "mixin apply for mod",
                "mixintransformererror",
                "mixin transformation",
                "critical injection failure",
                "invalidmixin",
                "mixin.injection.throwables",
            ],
        );
        return Some(d);
    }

    // 8) 模组加载失败（非缺前置的其它加载错误）。
    if lower.contains("failed to load mod")
        || lower.contains("modloadingexception")
        || lower.contains("mod loading has failed")
        || lower.contains("loadingfailedexception")
        || lower.contains("mod loading error")
        || lower.contains("error loading mod")
        || lower.contains("failed to load mods")
        || lower.contains("fml.modloading")
    {
        // 优先用日志里的 “Mod ID:” 字段（最准），没有再退回英文句子里的模组名。
        let mod_name = find_field(&lines, &["mod id:", "modid:"]).or_else(|| {
            find_field(
                &lines,
                &["exception loading mod", "error loading mod", "failed to load mod "],
            )
        });
        let summary = match &mod_name {
            Some(name) => format!("模组加载失败：{name} 无法加载，游戏因此启动失败。"),
            None => "模组加载失败：某个模组在启动阶段报错，游戏因此启动失败。".into(),
        };
        let mut d = Diagnosis::new(
            "mod-load-failed",
            &summary,
            &[
                "到「内容管理 → 模组」禁用最近新装或刚更新的模组，再逐个启用排查。",
                "检查该模组是否与当前游戏版本、加载器版本匹配；必要时重新下载。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "failed to load mod",
                "modloadingexception",
                "mod loading has failed",
                "loadingfailedexception",
                "mod loading error",
                "error loading mod",
                "fml.modloading",
            ],
        );
        return Some(d);
    }

    // 9) 游戏文件 / 加载器不完整：找不到主类或依赖类。
    if lower.contains("could not find or load main class")
        || lower.contains("noclassdeffounderror")
        || lower.contains("classnotfoundexception")
    {
        let missing = find_field(&lines, &["could not find or load main class", "classnotfoundexception:"]);
        let summary = match missing {
            Some(name) => format!("游戏文件或加载器不完整：找不到类 {name}。"),
            None => "游戏文件或加载器不完整：启动时找不到主类 / 依赖类。".into(),
        };
        let mut d = Diagnosis::new(
            "missing-class",
            &summary,
            &[
                "到「下载」页重新安装该版本或加载器，启动器会补齐缺失的库和资源。",
                "确认实例目录里的客户端 jar 没有被杀毒软件隔离。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "could not find or load main class",
                "noclassdeffound",
                "classnotfound",
            ],
        );
        return Some(d);
    }

    // 10) 模组与加载器 / 游戏版本错配。
    if lower.contains("nosuchmethoderror")
        || lower.contains("nosuchfielderror")
        || lower.contains("illegalaccesserror")
        || lower.contains("incompatibleclasschangeerror")
        || lower.contains("abstractmethoderror")
    {
        let mut d = Diagnosis::new(
            "loader-mismatch",
            "模组与加载器 / 游戏版本不匹配：调用了不存在的类成员或接口。",
            &[
                "检查模组支持的 Minecraft 版本和加载器版本，换用匹配的文件。",
                "Forge 整合包不要混装 Fabric 模组，反之亦然。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "nosuchmethoderror",
                "nosuchfielderror",
                "illegalaccesserror",
                "incompatibleclasschangeerror",
                "abstractmethoderror",
            ],
        );
        return Some(d);
    }

    // 11) 资源 / 依赖文件缺失或下载失败。
    if lower.contains("failed to download")
        || lower.contains("couldn't download")
        || lower.contains("unable to download")
        || lower.contains("filedownloadexception")
        || lower.contains("missing asset")
        || lower.contains("missing library")
        || lower.contains("failed to fetch")
    {
        let mut d = Diagnosis::new(
            "missing-assets",
            "游戏资源 / 依赖文件缺失或下载失败：启动器没能补齐游戏文件。",
            &[
                "检查网络连接；下载页可以切换 BMCLAPI 镜像后重试。",
                "到「下载」页重新安装该版本或加载器，让启动器重新校验并补齐文件。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "failed to download",
                "couldn't download",
                "unable to download",
                "filedownloadexception",
                "missing asset",
                "missing library",
                "failed to fetch",
            ],
        );
        return Some(d);
    }

    // 12) 图形环境初始化失败。
    if lower.contains("glfw")
        || lower.contains("opengl")
        || lower.contains("failed to create window")
        || lower.contains("egl")
        || lower.contains("vulkan")
        || lower.contains("couldn't set video mode")
        || lower.contains("pixel format")
    {
        let mut d = Diagnosis::new(
            "graphics",
            "图形环境初始化失败：创建游戏窗口或 OpenGL 上下文时出错。",
            &[
                "更新显卡驱动；远程桌面 / 虚拟机里尝试关闭硬件加速或改用软件渲染。",
                "Linux 下确认已安装显卡驱动和必要的 GL 库。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "glfw",
                "opengl",
                "create window",
                "egl",
                "vulkan",
                "video mode",
                "pixel format",
            ],
        );
        return Some(d);
    }

    // 13) 账号登录失效。
    if lower.contains("invalidcredentialsexception")
        || lower.contains("authenticationexception")
        || lower.contains("failed to login")
        || lower.contains("invalid session")
    {
        let mut d = Diagnosis::new(
            "auth",
            "登录状态失效：微软 / 第三方账号的令牌无法通过验证。",
            &[
                "到「账号管理」重新登录该账号，再启动游戏。",
                "第三方外置登录请确认认证服务器地址和 authlib-injector 正常。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "invalidcredential",
                "authenticationexception",
                "failed to login",
                "invalid session",
            ],
        );
        return Some(d);
    }

    // 14) 损坏或格式不对的模组文件。
    if lower.contains("is not a valid mod file") || lower.contains("invalid mod file") {
        let mut d = Diagnosis::new(
            "bad-mod-file",
            "mods 目录里有损坏或格式不对的文件。",
            &[
                "到「内容管理 → 模组」删除对应文件后重新下载。",
                "不要把资源包、光影或整合包直接放进 mods 目录。",
            ],
        );
        d.evidence = evidence(&lines, &["not a valid mod file", "invalid mod file"]);
        return Some(d);
    }

    // 15) JVM 原生崩溃（显卡驱动 / 本地库 / Java 本身）。
    if lower.contains("a fatal error has been detected by the java runtime environment")
        || lower.contains("hs_err_pid")
        || lower.contains("sigsegv")
        || lower.contains("sigbus")
    {
        let mut d = Diagnosis::new(
            "jvm-crash",
            "Java 运行时发生致命崩溃（JVM 原生错误）：常见原因是显卡驱动、模组里的本地库或 Java 本身损坏。",
            &[
                "更新显卡驱动；如果是更新模组后出现，先禁用最近加入的模组。",
                "到「Java 下载」页换一个匹配的 Java 版本重新安装。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &[
                "a fatal error has been detected by the java runtime environment",
                "hs_err_pid",
                "sigsegv",
                "sigbus",
            ],
        );
        return Some(d);
    }

    // 16) 日志里有未归类的异常：把最可疑的一行直接放进结论，避免只丢一句“看日志”。
    if lower.contains("exception in thread \"main\"")
        || lower.contains("fatal error")
        || lower.contains("caused by:")
        || lower.contains("exception")
    {
        let line = most_suspicious_line(&lines);
        let summary = match line {
            Some(line) => format!("游戏在启动阶段异常退出，最可疑的是：{line}"),
            None => "游戏在启动阶段异常退出，日志里有未归类的错误。".into(),
        };
        let mut d = Diagnosis::new(
            "generic-crash",
            &summary,
            &[
                "先禁用最近安装或更新的模组，再逐个启用排查。",
                "如果看不懂这一行，可以点下方「打开日志」查看完整堆栈或崩溃报告。",
            ],
        );
        d.evidence = evidence(&lines, &["exception", "fatal", "caused by", "error"]);
        return Some(d);
    }

    // 17) 进程异常退出（包含 Windows 常见退出码）。
    if let Some(exit_code) = code.filter(|c| *c != 0) {
        if log.trim().is_empty() {
            let mut d = Diagnosis::new(
                "no-log",
                "游戏启动后立刻退出，没有生成日志：通常是 Java 无法运行、启动参数有误，或游戏文件不完整。",
                &[
                    "到「实例设置」检查 Java 路径，确认能正常启动 Java。",
                    "到「下载」页重新校验 / 安装该版本，或在设置里清空自定义 JVM 参数后重试。",
                ],
            );
            d.evidence = Vec::new();
            return Some(d);
        }
        let suspicious = most_suspicious_line(&lines);
        let (rule_id, summary, tips): (&str, String, Vec<&str>) = match exit_code {
            -1073741819 => (
                "windows-access-violation",
                "游戏因 Windows 访问冲突（0xC0000005）崩溃：多数是显卡驱动、OpenGL 或带本地库的模组导致。".into(),
                vec![
                    "更新显卡驱动；关闭光影后再试。",
                    "到「内容管理 → 模组」禁用最近新装或带原生库的模组。",
                ],
            ),
            -1073740791 => (
                "windows-stack-buffer",
                "游戏因 Windows 栈缓冲区异常（0xC0000409）崩溃：常见于模组或显卡驱动崩溃。".into(),
                vec![
                    "先禁用最近安装或更新的模组，再逐个启用排查。",
                    "更新显卡驱动和 Java 版本。",
                ],
            ),
            -805306369 => (
                "windows-no-memory",
                "游戏进程因内存 / 系统资源不足被 Windows 终止。".into(),
                vec![
                    "关闭其他占用内存的程序，或到「实例设置」把最大内存调低一些。",
                    "减少同时安装的大型模组。",
                ],
            ),
            _ => (
                "unknown-exit",
                match &suspicious {
                    Some(line) => format!("游戏异常退出（退出码 {exit_code}），日志中最可疑的是：{line}"),
                    None => format!("游戏异常退出（退出码 {exit_code}），日志里没有命中已知错误模式。"),
                },
                vec![
                    "先禁用最近安装或更新的模组，再逐个启用排查。",
                    "点下方「打开日志」查看最后几十行或 crash-reports，通常能看到 Caused by。",
                ],
            ),
        };
        let mut d = Diagnosis::with_suggestions(rule_id, &summary, tips.into_iter().map(String::from).collect());
        d.evidence = if suspicious.is_some() {
            evidence(&lines, &["caused by", "exception", "error", "fatal", "failed", "missing", "warn"])
        } else {
            lines
                .iter()
                .rev()
                .filter(|l| !l.trim().is_empty())
                .take(4)
                .map(|l| l.trim().chars().take(240).collect())
                .collect()
        };
        return Some(d);
    }

    None
}

/// 诊断入口：`log` 为日志尾部文本。
pub fn diagnose(log: &str, code: Option<i32>, required_java: Option<u32>) -> Diagnosis {
    diagnose_with_context(
        log,
        code,
        &DiagnoseContext {
            required_java,
            current_java: None,
        },
    )
}

/// 带上下文诊断：可额外知道本次实际使用的 Java 主版本。
pub fn diagnose_with_context(log: &str, code: Option<i32>, ctx: &DiagnoseContext) -> Diagnosis {
    rule(log, code, ctx).unwrap_or_default()
}

/// 把启动器在拉起游戏前返回的错误（比如找不到 Java、内存设置错误、下载失败）
/// 也翻译成同一种简短诊断，前端用同一个弹窗展示。
#[tauri::command]
pub fn diagnose_launch_error(version_id: Option<String>, message: String) -> Diagnosis {
    let raw = message.trim();
    let lower = raw.to_lowercase();
    let first_line = raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(raw);
    let short = clip_chars(first_line, 150);

    // 先尝试按日志规则匹配消息里已经包含的异常（例如 Java 版本、内存不足、模组缺前置等）。
    // 传 None 而不是 Some(1)：这里只匹配明确的错误特征，不要把普通提示误判成“异常退出”。
    if let Some(mut d) = rule(raw, None, &DiagnoseContext::default()) {
        if !d.evidence.is_empty() {
            return d;
        }
        d.evidence = vec![raw.chars().take(400).collect()];
        return d;
    }

    let (rule_id, summary, tips): (&str, String, Vec<&str>) =
        if (lower.contains("未检测到可用 java") || lower.contains("没有找到可用 java"))
            || (lower.contains("java") && (lower.contains("路径") || lower.contains("找不到") || lower.contains("不存在")))
        {
            (
                "java-missing",
                format!("没有找到可用的 Java：{short}"),
                vec![
                    "到「Java 下载」页安装匹配游戏版本的 Java。",
                    "或者到「实例设置 → 实例 Java 路径」手动指定有效的 java 可执行文件。",
                ],
            )
        } else if lower.contains("尚未安装游戏本体")
            || lower.contains("缺少游戏本体")
            || lower.contains("游戏本体")
            || lower.contains("实例不存在")
        {
            (
                "missing-game",
                format!("实例不完整：{short}"),
                vec![
                    "到「下载」页重新安装对应原版版本，或在实例管理里检查该实例是否还在。",
                    "外部实例请确认游戏目录没有被移动或删除。",
                ],
            )
        } else if lower.contains("最大内存")
            || lower.contains("初始内存")
            || (lower.contains("内存") && lower.contains("不能"))
        {
            (
                "memory-config",
                format!("内存设置不正确：{short}"),
                vec![
                    "到「实例设置」调整初始内存 / 最大内存：初始内存填 0 或小于最大内存，最大内存不要超过物理内存的 60%–70%。",
                    "检查自定义 JVM 参数里的 -Xmx / -Xms 是否冲突。",
                ],
            )
        } else if lower.contains("启动进程失败") {
            (
                "spawn-failed",
                format!("无法启动 Java 进程：{short}"),
                vec![
                    "到「实例设置」确认 Java 路径可执行，文件没有被杀毒软件隔离。",
                    "Linux 下确认 Java 文件有执行权限；Windows 下确认路径没有引号或非法字符。",
                ],
            )
        } else if lower.contains("java") && (lower.contains("下载") || lower.contains("安装") || lower.contains("补装") || lower.contains("jre")) {
            (
                "java-install-failed",
                format!("自动安装 Java 失败：{short}"),
                vec![
                    "到「Java 下载」页选择对应主版本手动安装。",
                    "检查网络连接，或切换下载源后重试。",
                ],
            )
        } else if lower.contains("登录")
            || lower.contains("令牌")
            || lower.contains("认证")
            || lower.contains("auth")
            || lower.contains("token")
        {
            (
                "auth",
                format!("账号登录状态失效：{short}"),
                vec![
                    "到「账号管理」重新登录当前账号后再启动。",
                    "第三方外置登录请确认认证服务器地址可用。",
                ],
            )
        } else if lower.contains("供给失败")
            || lower.contains("下载失败")
            || lower.contains("网络")
            || lower.contains("超时")
            || lower.contains("连接")
            || lower.contains("http")
            || lower.contains("校验")
        {
            (
                "download-failed",
                format!("启动前准备游戏文件失败：{short}"),
                vec![
                    "检查网络连接；下载页可以切换 BMCLAPI 镜像后重试。",
                    "到「下载」页重新校验 / 安装该版本，补齐缺失文件。",
                ],
            )
        } else {
            (
                "launch-rejected",
                format!("启动器没能启动游戏：{short}"),
                vec![
                    "到「实例设置」检查 Java 路径和内存设置。",
                    "到「下载」页重新校验 / 安装该版本；如果仍然失败，点左侧「启动诊断」查看诊断日志。",
                ],
            )
        };

    let mut d = Diagnosis::with_suggestions(rule_id, &summary, tips.into_iter().map(String::from).collect());
    d.evidence = vec![format!(
        "{}{}",
        version_id
            .as_deref()
            .map(|id| format!("实例：{id}\n"))
            .unwrap_or_default(),
        raw.chars().take(600).collect::<String>()
    )];
    d
}

/// 命令：手动分析某个实例最近的日志（内容管理的「诊断」入口）。
#[tauri::command]
pub fn diagnose_instance(version_id: String) -> Result<Diagnosis, String> {
    let meta =
        crate::versions::load_instance(&version_id).ok_or_else(|| "实例不存在".to_string())?;
    let log = read_log_tail(&meta.run_dir());
    if log.trim().is_empty() {
        return Err("该实例还没有日志，先启动一次游戏再诊断".into());
    }
    let required = crate::java::required_major(&meta.local.mc_version);
    Ok(diagnose(&log, None, required))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_java_version_problem() {
        let d = diagnose(
            "java.lang.UnsupportedClassVersionError: net/minecraft/client/main/Main has been compiled by a more recent version",
            Some(1),
            Some(17),
        );
        assert_eq!(d.rule, "java-version");
        assert!(d.summary.contains("Java 17"));
    }

    #[test]
    fn java_version_summary_uses_actual_java_version() {
        let d = diagnose_with_context(
            "java.lang.UnsupportedClassVersionError: class file version 65.0",
            Some(1),
            &DiagnoseContext {
                required_java: Some(21),
                current_java: Some(17),
            },
        );
        assert_eq!(d.rule, "java-version");
        assert!(d.summary.contains("当前用的是 Java 17"));
        assert!(d.summary.contains("需要 Java 21"));
    }

    #[test]
    fn detects_missing_dependency_with_mod_names() {
        let d = diagnose(
            "Mod resolution failed\n\tMod ID: fabric-api, Requested by: sodium, Versions: [>=0.90]",
            Some(1),
            None,
        );
        assert_eq!(d.rule, "missing-dependency");
        assert!(d.summary.contains("fabric-api"));
        assert!(d.summary.contains("sodium"), "rule={} summary={}", d.rule, d.summary);
    }

    #[test]
    fn detects_out_of_memory() {
        let d = diagnose("java.lang.OutOfMemoryError: Java heap space", Some(1), None);
        assert_eq!(d.rule, "out-of-memory");
    }

    #[test]
    fn detects_memory_config_error() {
        let d = diagnose(
            "Error occurred during initialization of VM\nCould not reserve enough space for 8388608KB object heap",
            Some(1),
            None,
        );
        assert_eq!(d.rule, "memory-config");
        assert!(d.summary.contains("内存"));
    }

    #[test]
    fn detects_mixin_failure_with_mod_name() {
        let d = diagnose(
            "[main/ERROR] [mixin/]: Mixin apply for mod sodium failed: MixinTransformerError",
            Some(1),
            None,
        );
        assert_eq!(d.rule, "mixin-error");
        assert!(d.summary.contains("sodium"), "rule={} summary={}", d.rule, d.summary);
    }

    #[test]
    fn detects_mod_load_failure() {
        let d = diagnose(
            "Failed to load mod file mods/example-1.0.jar\nMod ID: example",
            Some(1),
            None,
        );
        assert_eq!(d.rule, "mod-load-failed");
        assert!(d.summary.contains("example"), "rule={} summary={}", d.rule, d.summary);
    }

    #[test]
    fn unknown_exit_includes_suspicious_line() {
        let d = diagnose(
            "[12:00:01] [main/ERROR] [minecraft/Main]: Something odd happened\njava.lang.IllegalStateException: bad state",
            Some(1),
            None,
        );
        assert_eq!(d.rule, "generic-crash");
        assert!(d.summary.contains("IllegalStateException"));
    }

    #[test]
    fn no_log_nonzero_exit_is_explained() {
        let d = diagnose("", Some(1), None);
        assert_eq!(d.rule, "no-log");
        assert!(d.summary.contains("没有生成日志"));
    }

    #[test]
    fn launch_error_maps_missing_java() {
        let d = diagnose_launch_error(None, "未检测到可用 Java，请在 Java 下载页安装或指定路径".into());
        assert_eq!(d.rule, "java-missing");
        assert!(d.summary.contains("没有找到可用的 Java"));
    }

    #[test]
    fn launch_error_maps_memory_config() {
        let d = diagnose_launch_error(None, "初始内存（4096M）不能大于最大内存（2048M）".into());
        assert_eq!(d.rule, "memory-config");
    }

    #[test]
    fn normal_log_with_exit_zero_is_empty() {
        let d = diagnose("Sound engine started\nStopping!", Some(0), None);
        assert!(d.summary.is_empty());
    }
}
