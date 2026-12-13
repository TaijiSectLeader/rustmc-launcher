//! 启动失败诊断：把原始日志里的常见错误翻译成用户能看懂的结论。
//!
//! 不追求覆盖所有崩溃，只处理启动器最常遇到的几类：Java 版本、内存、
//! 缺失前置、重复/不兼容模组、加载器版本错配、图形驱动和登录失效。

use std::fs;
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    /// 一句话结论。
    pub summary: String,
    /// 严重程度：error / warning。
    pub severity: String,
    /// 命中规则标识，便于前端或后续统计。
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

fn rule(log: &str, code: Option<i32>, required_java: Option<u32>) -> Option<Diagnosis> {
    let lower = log.to_lowercase();
    let lines: Vec<&str> = log.lines().collect();

    if lower.contains("unsupportedclassversionerror")
        || lower.contains("has been compiled by a more recent version of the java runtime")
        || lower.contains("class file version")
    {
        let java = required_java
            .map(|v| format!("该版本需要 Java {v}"))
            .unwrap_or_else(|| "该版本对 Java 版本有要求".into());
        let mut d = Diagnosis::new(
            "java-version",
            &format!("Java 版本不匹配：{java}，当前使用的 Java 太旧或太新。"),
            &[
                "到「Java 运行时」页下载匹配的版本，或为该实例手动指定 Java 路径。",
                "1.16.5 及以下用 Java 8，1.17–1.20.4 用 Java 17，1.20.5+ 用 Java 21。",
            ],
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

    if lower.contains("outofmemoryerror")
        || lower.contains("java heap space")
        || lower.contains("gc overhead limit exceeded")
    {
        let mut d = Diagnosis::new(
            "out-of-memory",
            "游戏内存不足：Java 堆在启动或加载模组时耗尽。",
            &[
                "到实例设置里把最大内存调高一些，但不要超过物理内存的 60%–70%。",
                "减少同时安装的大型模组，或关闭占用高的光影/资源包。",
            ],
        );
        d.evidence = evidence(
            &lines,
            &["outofmemoryerror", "java heap space", "gc overhead"],
        );
        return Some(d);
    }

    if lower.contains("missing or unsupported mandatory dependencies")
        || lower.contains("missing dependency")
        || lower.contains("which is missing")
        || lower.contains("requires mod")
        || lower.contains("requires any version of")
    {
        let mut d = Diagnosis::new(
            "missing-dependency",
            "缺少模组前置：某个模组声明了必需的前置，但 mods 目录里没有。",
            &[
                "回到「内容管理 → 模组」重新安装该模组，启动器会自动补全必需前置。",
                "检查前置是否被禁用，或版本是否与当前游戏版本/加载器匹配。",
            ],
        );
        d.evidence = evidence(&lines, &["missing", "requires", "dependency", "mod id"]);
        return Some(d);
    }

    if lower.contains("duplicate mods") || lower.contains("duplicate mod") {
        let mut d = Diagnosis::new(
            "duplicate-mod",
            "mods 目录里有重复模组：同一个模组存在多个版本。",
            &[
                "到「内容管理 → 模组」删除旧版本，只保留一个与当前游戏版本匹配的文件。",
                "如果使用外部实例，检查是否同时读了版本隔离目录和公共 mods。",
            ],
        );
        d.evidence = evidence(&lines, &["duplicate mod"]);
        return Some(d);
    }

    if lower.contains("incompatible mod set")
        || lower.contains("incompatible mods")
        || lower.contains("is incompatible with")
        || lower.contains("mod incompatibility")
    {
        let mut d = Diagnosis::new(
            "incompatible-mod",
            "模组之间不兼容：有模组明确声明了冲突关系。",
            &[
                "按日志里的模组名逐个禁用，二分排查是哪两个模组冲突。",
                "优先保留同一整合包/同一作者推荐的版本组合。",
            ],
        );
        d.evidence = evidence(&lines, &["incompatible", "conflict"]);
        return Some(d);
    }

    if lower.contains("could not find or load main class")
        || lower.contains("noclassdeffounderror")
        || lower.contains("classnotfoundexception")
    {
        let mut d = Diagnosis::new(
            "missing-class",
            "游戏文件或加载器不完整：启动时找不到主类/依赖类。",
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

    if lower.contains("nosuchmethoderror") || lower.contains("nosuchfielderror") {
        let mut d = Diagnosis::new(
            "loader-mismatch",
            "模组与加载器/游戏版本不匹配：调用了不存在的类成员。",
            &[
                "检查模组支持的 Minecraft 版本和加载器版本，换用匹配的文件。",
                "Forge 整合包不要混装 Fabric 模组，反之亦然。",
            ],
        );
        d.evidence = evidence(&lines, &["nosuchmethoderror", "nosuchfielderror"]);
        return Some(d);
    }

    if lower.contains("glfw")
        || lower.contains("opengl")
        || lower.contains("failed to create window")
    {
        let mut d = Diagnosis::new(
            "graphics",
            "图形环境初始化失败：创建游戏窗口或 OpenGL 上下文时出错。",
            &[
                "更新显卡驱动；远程桌面/虚拟机里尝试关闭硬件加速或使用软件渲染。",
                "Linux 下确认安装了显卡驱动和必要的 GL 库。",
            ],
        );
        d.evidence = evidence(&lines, &["glfw", "opengl", "create window"]);
        return Some(d);
    }

    if lower.contains("invalidcredentialsexception")
        || lower.contains("authenticationexception")
        || lower.contains("failed to login")
        || lower.contains("invalid session")
    {
        let mut d = Diagnosis::new(
            "auth",
            "登录状态失效：微软/第三方账号的令牌无法通过验证。",
            &[
                "到账号管理重新登录该账号，再启动游戏。",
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

    if lower.contains("exception in thread \"main\"") || lower.contains("fatal error") {
        let mut d = Diagnosis::new(
            "generic-crash",
            "游戏在启动阶段异常退出，日志里有未归类的错误。",
            &[
                "打开「日志」查看 latest.log 末尾的堆栈，或查看 crash-reports。",
                "先禁用最近安装的模组，再逐步启用排查。",
            ],
        );
        d.evidence = evidence(&lines, &["exception", "fatal", "caused by"]);
        return Some(d);
    }

    if code.is_some_and(|c| c != 0) {
        let mut d = Diagnosis::new(
            "unknown-exit",
            "游戏进程异常退出，但日志里没有命中已知错误模式。",
            &[
                "打开「日志」查看最后几十行，通常能找到 Caused by。",
                "如果是启动瞬间退出，优先检查 Java 版本和 mods 目录。",
            ],
        );
        d.evidence = lines
            .iter()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(4)
            .map(|l| l.trim().chars().take(240).collect())
            .collect();
        return Some(d);
    }

    None
}

/// 诊断入口：`log` 为日志尾部文本。
pub fn diagnose(log: &str, code: Option<i32>, required_java: Option<u32>) -> Diagnosis {
    rule(log, code, required_java).unwrap_or_default()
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
    fn detects_missing_dependency() {
        let d = diagnose(
            "Missing or unsupported mandatory dependencies:\n\tMod ID: fabric-api, Requested by: sodium",
            Some(1),
            None,
        );
        assert_eq!(d.rule, "missing-dependency");
    }

    #[test]
    fn detects_out_of_memory() {
        let d = diagnose("java.lang.OutOfMemoryError: Java heap space", Some(1), None);
        assert_eq!(d.rule, "out-of-memory");
    }

    #[test]
    fn normal_log_with_exit_zero_is_empty() {
        let d = diagnose("Sound engine started\nStopping!", Some(0), None);
        assert!(d.summary.is_empty());
    }
}
