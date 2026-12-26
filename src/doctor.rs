// Cross-platform ZRagy diagnostics (Pure Rust std-only, Apache-2.0).

use crate::gemini_client::{ensure_fresh_account_cookie, fetch_session_meta};
use crate::json::{obj, parse_json, JsonValue};
use crate::storage::{
    load_accounts, load_config, now_ms, pick_ready_account, preview_cache_dir, resolve_plugin_dir,
};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DoctorCheck {
    pub id: String,
    pub status: &'static str, // "pass" | "warn" | "fail"
    pub summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct ContextAudit {
    pub rules_bytes: usize,
    pub rules_est_tokens: usize,
    pub skills_count: usize,
    pub skills_frontmatter_bytes: usize,
    pub skills_est_tokens: usize,
    pub total_est_tokens: usize,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DoctorReport {
    pub version: String,
    pub home_dir: String,
    pub plugin_dir: Option<String>,
    pub checks: Vec<DoctorCheck>,
    pub context: ContextAudit,
}

impl DoctorReport {
    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == "fail")
    }

    pub fn format_markdown(&self) -> String {
        let mut out = format!(
            "**ZRagy Doctor (`v{}`)**\n- Home: `{}`\n- Plugin dir: `{}`\n",
            self.version,
            self.home_dir,
            self.plugin_dir.as_deref().unwrap_or("(not found)")
        );
        for c in &self.checks {
            let tag = match c.status {
                "pass" => "PASS",
                "warn" => "WARN",
                _ => "FAIL",
            };
            out.push_str(&format!("- [{}] `{}`: {}\n", tag, c.id, c.summary));
        }
        out.push_str(&format!(
            "- Context estimate: `~{}` tokens (`rules`: {} B / ~{} tok, `skills`: {} files / {} B / ~{} tok)",
            self.context.total_est_tokens,
            self.context.rules_bytes,
            self.context.rules_est_tokens,
            self.context.skills_count,
            self.context.skills_frontmatter_bytes,
            self.context.skills_est_tokens
        ));
        for issue in &self.context.issues {
            out.push_str(&format!("\n  - {}", issue));
        }
        out
    }

    pub fn to_json_value(&self) -> JsonValue {
        let checks = self
            .checks
            .iter()
            .map(|c| {
                obj(vec![
                    ("id", JsonValue::String(c.id.clone())),
                    ("status", JsonValue::String(c.status.to_string())),
                    ("summary", JsonValue::String(c.summary.clone())),
                ])
            })
            .collect();
        let issues = self
            .context
            .issues
            .iter()
            .map(|s| JsonValue::String(s.clone()))
            .collect();
        obj(vec![
            ("version", JsonValue::String(self.version.clone())),
            ("ok", JsonValue::Bool(!self.has_failures())),
            ("home_dir", JsonValue::String(self.home_dir.clone())),
            (
                "plugin_dir",
                JsonValue::String(self.plugin_dir.clone().unwrap_or_default()),
            ),
            ("checks", JsonValue::Array(checks)),
            (
                "context",
                obj(vec![
                    (
                        "rules_bytes",
                        JsonValue::Number(self.context.rules_bytes as f64),
                    ),
                    (
                        "rules_est_tokens",
                        JsonValue::Number(self.context.rules_est_tokens as f64),
                    ),
                    (
                        "skills_count",
                        JsonValue::Number(self.context.skills_count as f64),
                    ),
                    (
                        "skills_frontmatter_bytes",
                        JsonValue::Number(self.context.skills_frontmatter_bytes as f64),
                    ),
                    (
                        "skills_est_tokens",
                        JsonValue::Number(self.context.skills_est_tokens as f64),
                    ),
                    (
                        "total_est_tokens",
                        JsonValue::Number(self.context.total_est_tokens as f64),
                    ),
                    ("issues", JsonValue::Array(issues)),
                ]),
            ),
        ])
    }
}

fn est_tokens(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        (bytes + 3) / 4
    }
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{}.exe", name)
    } else {
        name.to_string()
    }
}

#[cfg(unix)]
fn unix_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o777)
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        unix_mode(path).map(|m| m & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn parse_skill_frontmatter(raw: &str) -> Option<(String, String)> {
    let normalized = raw.replace("\r\n", "\n");
    let rest = normalized.strip_prefix("---\n")?;
    let end = rest.find("\n---\n").or_else(|| rest.find("\n---"))?;
    let header = &rest[..end];
    let mut name = String::new();
    let mut desc = String::new();
    for line in header.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("name:") {
            name = v.trim().trim_matches('"').trim_matches('\'').to_string();
        } else if let Some(v) = t.strip_prefix("description:") {
            desc = v.trim().trim_matches('"').trim_matches('\'').to_string();
        }
    }
    Some((name, desc))
}

fn extract_command_executable(cmd: &str) -> String {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(quote) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let rest = &trimmed[quote.len_utf8()..];
        if let Some(end) = rest.find(quote) {
            return rest[..end].to_string();
        }
        return rest.to_string();
    }
    let end = trimmed
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(trimmed.len());
    trimmed[..end].to_string()
}

fn has_sh_on_path() -> bool {
    #[cfg(unix)]
    {
        if Path::new("/bin/sh").is_file() || Path::new("/system/bin/sh").is_file() {
            return true;
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            if dir.join(exe_name("sh")).is_file() || dir.join("sh").is_file() {
                return true;
            }
        }
    }
    false
}

fn strip_code_spans_and_fences(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_fence = false;
    for line in raw.lines() {
        let lead = line.trim_start();
        if lead.starts_with("```") || lead.starts_with("~~~") {
            in_fence = !in_fence;
            out.push('\n');
            continue;
        }
        if in_fence {
            out.push('\n');
            continue;
        }
        let mut in_tick = false;
        for ch in line.chars() {
            if ch == '`' {
                in_tick = !in_tick;
            } else if !in_tick {
                out.push(ch);
            }
        }
        out.push('\n');
    }
    out
}

fn check_relative_md_links(skill_dir: &Path, body: &str, folder: &str, issues: &mut Vec<String>) {
    let scrubbed = strip_code_spans_and_fences(body);
    let mut rest = scrubbed.as_str();
    while let Some(open) = rest.find("](") {
        let after = &rest[open + 2..];
        let Some(close) = after.find(')') else {
            break;
        };
        let target = after[..close].trim();
        rest = &after[close + 1..];
        if target.is_empty()
            || target.starts_with("http://")
            || target.starts_with("https://")
            || target.starts_with("file://")
            || target.starts_with('#')
            || target.starts_with("mailto:")
        {
            continue;
        }
        let clean = target.split('#').next().unwrap_or(target).trim();
        let path_only = clean.split_whitespace().next().unwrap_or("").trim();
        if path_only.is_empty() || path_only.contains('`') {
            continue;
        }
        let candidate = skill_dir.join(path_only);
        if !candidate.exists() {
            issues.push(format!("{}: broken relative link `{}`", folder, path_only));
        }
    }
}

fn audit_rules_and_skills(plugin_dir: &Path) -> (ContextAudit, DoctorCheck) {
    let mut audit = ContextAudit::default();

    let rules_path = plugin_dir.join("rules").join("AGENTS.md");
    if rules_path.is_file() {
        match fs::read_to_string(&rules_path) {
            Ok(txt) => {
                audit.rules_bytes = txt.len();
                audit.rules_est_tokens = est_tokens(txt.len());
                if txt.len() > 1600 {
                    audit.issues.push(format!(
                        "rules/AGENTS.md exceeds 1600 B ({} B)",
                        txt.len()
                    ));
                }
                if txt.contains('\u{2014}') {
                    audit
                        .issues
                        .push("rules/AGENTS.md contains em dash character".to_string());
                }
            }
            Err(e) => audit
                .issues
                .push(format!("rules/AGENTS.md unreadable: {}", e)),
        }
    } else {
        audit.issues.push("rules/AGENTS.md missing".to_string());
    }

    let skills_dir = plugin_dir.join("skills");
    let forbidden = [
        "You are",
        "PROACTIVELY",
        "$ARGUMENTS",
        "Task tool",
        "[Extended thinking:]",
    ];
    if skills_dir.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(&skills_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        entries.sort();
        for dir in entries {
            let folder = match dir.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if folder.starts_with('.') {
                continue;
            }
            let md_path = dir.join("SKILL.md");
            if !md_path.is_file() {
                audit.issues.push(format!("{}: missing SKILL.md", folder));
                continue;
            }
            let raw = match fs::read_to_string(&md_path) {
                Ok(s) => s,
                Err(e) => {
                    audit.issues.push(format!("{}: unreadable SKILL.md ({})", folder, e));
                    continue;
                }
            };
            audit.skills_count += 1;
            match parse_skill_frontmatter(&raw) {
                Some((name, desc)) => {
                    audit.skills_frontmatter_bytes += name.len() + desc.len();
                    if name != folder {
                        audit.issues.push(format!(
                            "{}: frontmatter name `{}` != folder",
                            folder, name
                        ));
                    }
                    if desc.is_empty() {
                        audit.issues.push(format!("{}: empty description", folder));
                    } else if desc.len() > 115 {
                        audit.issues.push(format!(
                            "{}: description too long ({} > 115 chars)",
                            folder,
                            desc.len()
                        ));
                    }
                    for bad in &forbidden {
                        if desc.contains(bad) || raw.contains(bad) {
                            audit
                                .issues
                                .push(format!("{}: contains forbidden token `{}`", folder, bad));
                        }
                    }
                }
                None => {
                    audit
                        .issues
                        .push(format!("{}: missing YAML frontmatter", folder));
                }
            }
            if raw.contains('\u{2014}') {
                audit
                    .issues
                    .push(format!("{}: contains em dash character", folder));
            }
            if !raw.contains("## Do not use this skill when") {
                audit.issues.push(format!(
                    "{}: missing `## Do not use this skill when`",
                    folder
                ));
            }
            check_relative_md_links(&dir, &raw, &folder, &mut audit.issues);
        }
    } else {
        audit.issues.push("skills/ directory missing".to_string());
    }

    audit.skills_est_tokens = est_tokens(audit.skills_frontmatter_bytes);
    audit.total_est_tokens = audit.rules_est_tokens + audit.skills_est_tokens;

    let check = if audit.issues.is_empty() {
        DoctorCheck {
            id: "skills_and_context".to_string(),
            status: "pass",
            summary: format!(
                "{} skills, rules {} B, est ~{} tokens",
                audit.skills_count, audit.rules_bytes, audit.total_est_tokens
            ),
        }
    } else {
        DoctorCheck {
            id: "skills_and_context".to_string(),
            status: "warn",
            summary: format!(
                "{} issue(s): {}",
                audit.issues.len(),
                audit.issues.join("; ")
            ),
        }
    };
    (audit, check)
}

fn check_command_target(plugin_dir: &Path, base: &Path, cmd: &str) -> Result<String, String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("empty command".to_string());
    }
    let norm = trimmed.replace('\\', "/");
    if norm.contains("zragy-run.sh") {
        let script = plugin_dir.join("scripts").join("zragy-run.sh");
        if !script.is_file() {
            return Err(format!("missing wrapper script {:?}", script));
        }
        if cfg!(windows) && !has_sh_on_path() {
            return Err(
                "Windows requires running /zragy-setup (scripts\\zragy-setup.cmd)".to_string(),
            );
        }
        return Ok(format!("wrapper `{}` present", norm));
    }
    let exe = extract_command_executable(trimmed);
    if exe.is_empty() {
        return Err("empty executable in command".to_string());
    }
    let exe_norm = exe.replace('\\', "/");
    let rel = exe_norm.trim_start_matches("./");
    let candidate = if Path::new(&exe).is_absolute() {
        PathBuf::from(&exe)
    } else {
        plugin_dir.join(rel)
    };
    if candidate.is_file() {
        if is_executable(&candidate) {
            return Ok(format!("target `{}` executable", exe));
        }
        return Err(format!("target `{}` is not executable", exe));
    }
    let base_bin = base.join("bin").join(exe_name("zragy-hook"));
    if exe_norm.contains("zragy-hook") && base_bin.is_file() && is_executable(&base_bin) {
        return Ok(format!("fallback binary `{}` executable", base_bin.display()));
    }
    Err(format!("command target missing: `{}`", exe))
}

pub fn run_doctor(
    base: &Path,
    plugin_dir_override: Option<&Path>,
    check_network: bool,
) -> DoctorReport {
    let home_buf = if plugin_dir_override.is_none() {
        env::var("HOME")
            .or_else(|_| env::var("USERPROFILE"))
            .ok()
            .map(PathBuf::from)
    } else {
        None
    };
    run_doctor_with_home(base, plugin_dir_override, home_buf.as_deref(), check_network)
}

pub fn run_doctor_with_home(
    base: &Path,
    plugin_dir_override: Option<&Path>,
    home_override: Option<&Path>,
    check_network: bool,
) -> DoctorReport {
    let mut checks: Vec<DoctorCheck> = Vec::new();
    let plugin_dir = plugin_dir_override
        .map(PathBuf::from)
        .or_else(resolve_plugin_dir);

    // 1. Home dir check
    if base.is_dir() {
        #[cfg(unix)]
        {
            if let Some(m) = unix_mode(base) {
                if m & 0o077 != 0 {
                    checks.push(DoctorCheck {
                        id: "home_dir".to_string(),
                        status: "warn",
                        summary: format!("mode {:o} is broader than 700", m),
                    });
                } else {
                    checks.push(DoctorCheck {
                        id: "home_dir".to_string(),
                        status: "pass",
                        summary: format!("present (mode {:o})", m),
                    });
                }
            } else {
                checks.push(DoctorCheck {
                    id: "home_dir".to_string(),
                    status: "pass",
                    summary: "present".to_string(),
                });
            }
        }
        #[cfg(not(unix))]
        checks.push(DoctorCheck {
            id: "home_dir".to_string(),
            status: "pass",
            summary: "present".to_string(),
        });
    } else {
        checks.push(DoctorCheck {
            id: "home_dir".to_string(),
            status: "warn",
            summary: "directory not initialized yet".to_string(),
        });
    }

    // 2. Legacy / duplicate install conflict check
    if let Some(home) = home_override {
        let legacy = home
            .join(".gemini")
            .join("antigravity")
            .join("plugins")
            .join("zragy");
        let global_cfg = home
            .join(".gemini")
            .join("config")
            .join("plugins")
            .join("zragy");
        let agents_cfg = home.join(".agents").join("plugins").join("zragy");
        let mut conflicts = Vec::new();
        if legacy.exists() {
            conflicts.push(format!("legacy {}", legacy.display()));
        }
        if global_cfg.is_dir() && agents_cfg.is_dir() {
            conflicts.push(format!(
                "duplicate {} and {}",
                global_cfg.display(),
                agents_cfg.display()
            ));
        }
        if conflicts.is_empty() {
            checks.push(DoctorCheck {
                id: "legacy_conflict".to_string(),
                status: "pass",
                summary: "no legacy or duplicate plugin directories".to_string(),
            });
        } else {
            checks.push(DoctorCheck {
                id: "legacy_conflict".to_string(),
                status: "warn",
                summary: conflicts.join("; "),
            });
        }
    }

    let mut context = ContextAudit::default();

    // 3-7. Plugin directory checks
    match plugin_dir.as_deref() {
        Some(pdir) if pdir.is_dir() => {
            // 3. plugin.json
            let pj_path = pdir.join("plugin.json");
            match fs::read_to_string(&pj_path).ok().and_then(|s| parse_json(&s).ok()) {
                Some(pj) => {
                    let ver = pj.get("version").and_then(|v| v.as_str()).unwrap_or("");
                    if ver == env!("CARGO_PKG_VERSION") {
                        checks.push(DoctorCheck {
                            id: "plugin_manifest".to_string(),
                            status: "pass",
                            summary: format!("version `{}` matches binary", ver),
                        });
                    } else {
                        checks.push(DoctorCheck {
                            id: "plugin_manifest".to_string(),
                            status: "warn",
                            summary: format!(
                                "version `{}` != binary `{}`",
                                ver,
                                env!("CARGO_PKG_VERSION")
                            ),
                        });
                    }
                }
                None => checks.push(DoctorCheck {
                    id: "plugin_manifest".to_string(),
                    status: "fail",
                    summary: "plugin.json missing or invalid JSON".to_string(),
                }),
            }

            // 4. hooks.json
            let hooks_path = pdir.join("hooks.json");
            match fs::read_to_string(&hooks_path)
                .ok()
                .and_then(|s| parse_json(&s).ok())
            {
                Some(hj) => {
                    let pre = hj
                        .get("zragy")
                        .and_then(|z| z.get("PreInvocation"))
                        .and_then(|a| a.as_array())
                        .and_then(|a| a.first());
                    match pre {
                        Some(entry) => {
                            let timeout =
                                entry.get("timeout").and_then(|v| v.as_u64()).unwrap_or(0);
                            let cmd = entry.get("command").and_then(|v| v.as_str()).unwrap_or("");
                            if timeout < 180 {
                                checks.push(DoctorCheck {
                                    id: "hooks_config".to_string(),
                                    status: "fail",
                                    summary: format!("PreInvocation timeout {} < 180", timeout),
                                });
                            } else {
                                match check_command_target(pdir, base, cmd) {
                                    Ok(msg) => checks.push(DoctorCheck {
                                        id: "hooks_config".to_string(),
                                        status: "pass",
                                        summary: format!("timeout={}s, {}", timeout, msg),
                                    }),
                                    Err(msg) => checks.push(DoctorCheck {
                                        id: "hooks_config".to_string(),
                                        status: "fail",
                                        summary: msg,
                                    }),
                                }
                            }
                        }
                        None => checks.push(DoctorCheck {
                            id: "hooks_config".to_string(),
                            status: "fail",
                            summary: "zragy.PreInvocation[0] missing".to_string(),
                        }),
                    }
                }
                None => checks.push(DoctorCheck {
                    id: "hooks_config".to_string(),
                    status: "fail",
                    summary: "hooks.json missing or invalid JSON".to_string(),
                }),
            }

            // 5. mcp_config.json
            let mcp_path = pdir.join("mcp_config.json");
            match fs::read_to_string(&mcp_path)
                .ok()
                .and_then(|s| parse_json(&s).ok())
            {
                Some(mj) => {
                    let srv = mj.get("mcpServers").and_then(|s| s.get("zragy"));
                    let cmd = srv
                        .and_then(|z| z.get("command"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let args_joined = srv
                        .and_then(|z| z.get("args"))
                        .and_then(|a| a.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    if cmd.trim().is_empty() {
                        checks.push(DoctorCheck {
                            id: "mcp_config".to_string(),
                            status: "fail",
                            summary: "mcpServers.zragy.command missing".to_string(),
                        });
                    } else {
                        let exe = extract_command_executable(cmd);
                        let exe_norm = exe.replace('\\', "/");
                        let combined = format!("{} {}", cmd, args_joined).replace('\\', "/");
                        if combined.contains("zragy-run.sh") || combined.contains("zragy-mcp") {
                            if cfg!(windows)
                                && (exe_norm == "sh" || exe_norm.ends_with("/sh"))
                                && !has_sh_on_path()
                            {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "fail",
                                    summary: "Windows requires running /zragy-setup (scripts\\zragy-setup.cmd)".to_string(),
                                });
                            } else {
                                let has_wrapper = combined.contains("zragy-run.sh")
                                    && pdir.join("scripts").join("zragy-run.sh").is_file();
                                let has_bundled = is_executable(&pdir.join("bin").join(exe_name("zragy-mcp")));
                                let has_cached = is_executable(&base.join("bin").join(exe_name("zragy-mcp")));
                                let has_direct_abs = Path::new(&exe).is_absolute()
                                    && Path::new(&exe).is_file()
                                    && !exe_norm.ends_with("/sh");
                                let has_direct_rel = pdir.join(exe_norm.trim_start_matches("./")).is_file()
                                    && exe_norm != "sh";
                                if has_wrapper || has_bundled || has_cached || has_direct_abs || has_direct_rel {
                                    checks.push(DoctorCheck {
                                        id: "mcp_config".to_string(),
                                        status: "pass",
                                        summary: format!("command `{}` resolved", exe),
                                    });
                                } else {
                                    checks.push(DoctorCheck {
                                        id: "mcp_config".to_string(),
                                        status: "fail",
                                        summary: format!("command target missing: `{}`", cmd),
                                    });
                                }
                            }
                        } else {
                            let ok = if Path::new(&exe).is_absolute() {
                                Path::new(&exe).is_file()
                            } else {
                                pdir.join(exe_norm.trim_start_matches("./")).is_file()
                                    || base.join("bin").join(exe_name("zragy-mcp")).is_file()
                            };
                            if ok {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "pass",
                                    summary: format!("command `{}` resolved", exe),
                                });
                            } else {
                                checks.push(DoctorCheck {
                                    id: "mcp_config".to_string(),
                                    status: "fail",
                                    summary: format!("command target missing: `{}`", exe),
                                });
                            }
                        }
                    }
                }
                None => checks.push(DoctorCheck {
                    id: "mcp_config".to_string(),
                    status: "fail",
                    summary: "mcp_config.json missing or invalid JSON".to_string(),
                }),
            }

            // 6. Binaries check
            let bundled_bin = pdir.join("bin");
            let bin_root = if bundled_bin.is_dir() {
                Some(bundled_bin)
            } else if base.join("bin").is_dir() {
                Some(base.join("bin"))
            } else {
                None
            };
            if let Some(bdir) = bin_root {
                let mut bad = Vec::new();
                for name in ["zragy", "zragy-hook", "zragy-mcp"] {
                    let target = bdir.join(exe_name(name));
                    if !target.is_file() {
                        bad.push(format!("missing {}", name));
                    } else if !is_executable(&target) {
                        bad.push(format!("not executable {}", name));
                    }
                }
                if bad.is_empty() {
                    checks.push(DoctorCheck {
                        id: "binaries".to_string(),
                        status: "pass",
                        summary: format!("3/3 binaries ready in `{}`", bdir.display()),
                    });
                } else {
                    checks.push(DoctorCheck {
                        id: "binaries".to_string(),
                        status: "fail",
                        summary: bad.join(", "),
                    });
                }
            } else if pdir.join("scripts").join("zragy-run.sh").is_file() {
                checks.push(DoctorCheck {
                    id: "binaries".to_string(),
                    status: "pass",
                    summary: "bootstrap wrapper `scripts/zragy-run.sh` present".to_string(),
                });
            } else {
                checks.push(DoctorCheck {
                    id: "binaries".to_string(),
                    status: "fail",
                    summary: "no bin/ directory or bootstrap wrapper found".to_string(),
                });
            }

            // 7. Skills & context budget audit
            let (audit, ctx_check) = audit_rules_and_skills(pdir);
            context = audit;
            checks.push(ctx_check);
        }
        _ => checks.push(DoctorCheck {
            id: "plugin_dir".to_string(),
            status: "fail",
            summary: "ZRagy plugin directory not found".to_string(),
        }),
    }

    // 8. Accounts & preview cache (never prints cookies)
    let cfg = load_config(base);
    let mut accounts = load_accounts(base);
    let now = now_ms();
    let ready_count = accounts
        .iter()
        .filter(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
        .count();
    let cooldown_count = accounts
        .iter()
        .filter(|a| a.cooldown_until_ms > now)
        .count();
    let perm_warns: Vec<String> = {
        #[cfg(unix)]
        {
            let mut warns = Vec::new();
            let acc_dir = base.join("accounts");
            if let Ok(entries) = fs::read_dir(&acc_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Some(m) = unix_mode(&p) {
                            if m & 0o077 != 0 {
                                warns.push(format!(
                                    "{} mode {:o}",
                                    p.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                                    m
                                ));
                            }
                        }
                    }
                }
            }
            warns
        }
        #[cfg(not(unix))]
        {
            Vec::new()
        }
    };
    let cache_dir = preview_cache_dir(base);
    let cache_count = fs::read_dir(&cache_dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.path().is_file())
                .count()
        })
        .unwrap_or(0);
    let acc_status = if !perm_warns.is_empty() || cache_count > 40 {
        "warn"
    } else {
        "pass"
    };
    let mut acc_summary = format!(
        "{} total ({} ready, {} cooldown_429), cache {} / 40",
        accounts.len(),
        ready_count,
        cooldown_count,
        cache_count
    );
    if !perm_warns.is_empty() {
        acc_summary.push_str(&format!("; perms: {}", perm_warns.join(", ")));
    }
    checks.push(DoctorCheck {
        id: "accounts".to_string(),
        status: acc_status,
        summary: acc_summary,
    });

    // 9. Optional live network probe
    if check_network {
        let active_idx = accounts
            .iter()
            .position(|a| {
                a.id == cfg.active_account_id && a.cooldown_until_ms <= now && !a.cookie.is_empty()
            })
            .or_else(|| {
                accounts
                    .iter()
                    .position(|a| a.cooldown_until_ms <= now && !a.cookie.is_empty())
            });
        if let Some(idx) = active_idx {
            let _ = ensure_fresh_account_cookie(base, &mut accounts[idx], false);
            match fetch_session_meta(&accounts[idx].cookie) {
                Ok(meta) => {
                    let lbl = if !meta.email.is_empty() {
                        meta.email.as_str()
                    } else if !accounts[idx].email.is_empty() {
                        accounts[idx].email.as_str()
                    } else {
                        accounts[idx].id.as_str()
                    };
                    checks.push(DoctorCheck {
                        id: "network".to_string(),
                        status: "pass",
                        summary: format!(
                            "authenticated as `{}` (agent_supported={})",
                            lbl, meta.agent_supported
                        ),
                    });
                }
                Err(e) => checks.push(DoctorCheck {
                    id: "network".to_string(),
                    status: "fail",
                    summary: format!("live check failed: {}", e),
                }),
            }
        } else if pick_ready_account(&accounts, &cfg.active_account_id, now).is_none() {
            checks.push(DoctorCheck {
                id: "network".to_string(),
                status: "warn",
                summary: "skipped (no ready account connected)".to_string(),
            });
        }
    }

    DoctorReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        home_dir: base.display().to_string(),
        plugin_dir: plugin_dir.map(|p| p.display().to_string()),
        checks,
        context,
    }
}
