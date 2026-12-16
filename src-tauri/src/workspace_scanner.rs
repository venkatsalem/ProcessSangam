use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::types::{DiscoveredServiceCandidate, ProcessKind, ServiceType};

const MAX_DEPTH: usize = 3;

fn should_skip_dir(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    matches!(
        name,
        "node_modules" | "dist" | "dist-electron" | "build" | "target" | "release" | "__pycache__"
    )
}

fn pick_wrapper(
    file_names: &HashSet<String>,
    windows_wrapper: &str,
    unix_wrapper: &str,
    global_tool: &str,
) -> String {
    if cfg!(windows) {
        if file_names.contains(windows_wrapper) {
            windows_wrapper.to_owned()
        } else {
            global_tool.to_owned()
        }
    } else if file_names.contains(unix_wrapper) {
        format!("sh ./{}", unix_wrapper)
    } else {
        global_tool.to_owned()
    }
}

fn port_text_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(?:--port|-p|PORT=)\s*(\d{2,5})").unwrap())
}

fn server_port_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"server\.port\s*[:=]\s*(\d{2,5})").unwrap())
}

fn yaml_port_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"port:\s*(\d{2,5})").unwrap())
}

fn infer_ports_from_text(text: &str) -> Option<Vec<u16>> {
    let caps = port_text_re().captures(text)?;
    let port: u16 = caps.get(1)?.as_str().parse().ok()?;
    if port > 0 {
        Some(vec![port])
    } else {
        None
    }
}

fn infer_java_ports(dir: &Path) -> Option<Vec<u16>> {
    let candidates = [
        dir.join("src").join("main").join("resources").join("application.properties"),
        dir.join("src").join("main").join("resources").join("application.yml"),
        dir.join("src").join("main").join("resources").join("application.yaml"),
    ];
    for file in candidates {
        let Ok(content) = fs::read_to_string(&file) else {
            continue;
        };
        if let Some(caps) = server_port_re().captures(&content) {
            if let Ok(port) = caps.get(1).unwrap().as_str().parse::<u16>() {
                if port > 0 {
                    return Some(vec![port]);
                }
            }
        }
        if let Some(caps) = yaml_port_re().captures(&content) {
            if let Ok(port) = caps.get(1).unwrap().as_str().parse::<u16>() {
                if port > 0 {
                    return Some(vec![port]);
                }
            }
        }
    }
    None
}

pub fn scan_folder_for_services(root_folder: &Path) -> Vec<DiscoveredServiceCandidate> {
    let mut candidates = Vec::new();
    let root_name = root_folder
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Workspace")
        .to_owned();

    walk(root_folder, 0, &root_name, &mut candidates);
    candidates
}

fn walk(
    dir: &Path,
    depth: usize,
    group_name: &str,
    candidates: &mut Vec<DiscoveredServiceCandidate>,
) {
    if depth > MAX_DEPTH {
        return;
    }

    let Ok(entries_iter) = fs::read_dir(dir) else {
        return;
    };

    let mut file_names = HashSet::new();
    let mut subdirs = Vec::new();
    let mut script_files: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries_iter.flatten() {
        let p = entry.path();
        if let Some(name) = entry.file_name().to_str() {
            if p.is_dir() {
                if !should_skip_dir(name) {
                    subdirs.push(p);
                }
            } else if p.is_file() {
                file_names.insert(name.to_owned());
                let lower = name.to_lowercase();
                if [".ps1", ".sh", ".zsh", ".bat", ".cmd"]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
                {
                    script_files.push((name.to_owned(), p));
                }
            }
        }
    }

    let dir_str = dir.to_string_lossy().into_owned();
    let folder_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(group_name)
        .to_owned();

    // 1. Node / package.json
    if file_names.contains("package.json") {
        let pkg_path = dir.join("package.json");
        if let Ok(raw) = fs::read_to_string(&pkg_path) {
            if let Ok(Value::Object(pkg)) = serde_json::from_str::<Value>(&raw) {
                let pkg_name = pkg
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_owned());

                if let Some(Value::Object(scripts)) = pkg.get("scripts") {
                    let preferred = ["dev", "start", "serve", "watch", "backend", "api"];
                    let mut picked: Vec<(&String, &Value)> = scripts
                        .iter()
                        .filter(|(k, _)| {
                            preferred
                                .iter()
                                .any(|p| k.as_str() == *p || k.starts_with(&format!("{}:", p)))
                        })
                        .collect();

                    if picked.is_empty() {
                        picked = scripts.iter().take(3).collect();
                    }

                    let runner = if file_names.contains("pnpm-lock.yaml") {
                        "pnpm"
                    } else if file_names.contains("yarn.lock") {
                        "yarn"
                    } else {
                        "npm"
                    };

                    let pkg_path_str = pkg_path.to_string_lossy().into_owned();
                    for (script_key, script_val) in picked {
                        let cmd = if runner == "yarn" {
                            format!("yarn {}", script_key)
                        } else {
                            format!("{} run {}", runner, script_key)
                        };
                        let label_base = pkg_name.as_deref().unwrap_or(&folder_name);
                        let script_text = script_val.as_str().unwrap_or("");
                        candidates.push(DiscoveredServiceCandidate {
                            temp_id: format!("{}::{}", pkg_path_str, script_key),
                            name: format!("{} ({})", label_base, script_key),
                            group: group_name.to_owned(),
                            service_type: ServiceType::Node,
                            command: cmd,
                            cwd: dir_str.clone(),
                            ports: infer_ports_from_text(script_text),
                            source_file: pkg_path_str.clone(),
                            kind: ProcessKind::Service,
                            script_path: None,
                        });
                    }
                }
            }
        }
    }

    // 2. Maven (pom.xml)
    if file_names.contains("pom.xml") {
        let pom_path = dir.join("pom.xml");
        let pom_text = fs::read_to_string(&pom_path).unwrap_or_default();
        let is_spring_boot = pom_text.contains("spring-boot");
        let mvn_cmd = pick_wrapper(&file_names, "mvnw.cmd", "mvnw", "mvn");
        if is_spring_boot || depth > 0 {
            let pom_str = pom_path.to_string_lossy().into_owned();
            candidates.push(DiscoveredServiceCandidate {
                temp_id: format!("{}::mvn", pom_str),
                name: folder_name.clone(),
                group: group_name.to_owned(),
                service_type: ServiceType::Java,
                command: if is_spring_boot {
                    format!("{} spring-boot:run", mvn_cmd)
                } else {
                    format!("{} test-compile exec:java", mvn_cmd)
                },
                cwd: dir_str.clone(),
                ports: infer_java_ports(dir),
                source_file: pom_str,
                kind: ProcessKind::Service,
                script_path: None,
            });
        }
    }

    // 3. Gradle
    if file_names.contains("build.gradle") || file_names.contains("build.gradle.kts") {
        let gradle_file = if file_names.contains("build.gradle.kts") {
            "build.gradle.kts"
        } else {
            "build.gradle"
        };
        let gradle_path = dir.join(gradle_file);
        let gradlew = pick_wrapper(&file_names, "gradlew.bat", "gradlew", "gradle");
        let gradle_text = fs::read_to_string(&gradle_path).unwrap_or_default();
        let is_spring = gradle_text.contains("org.springframework.boot");
        let gradle_str = gradle_path.to_string_lossy().into_owned();
        candidates.push(DiscoveredServiceCandidate {
            temp_id: format!("{}::gradle", gradle_str),
            name: folder_name.clone(),
            group: group_name.to_owned(),
            service_type: ServiceType::Java,
            command: if is_spring {
                format!("{} bootRun", gradlew)
            } else {
                format!("{} run", gradlew)
            },
            cwd: dir_str.clone(),
            ports: infer_java_ports(dir),
            source_file: gradle_str,
            kind: ProcessKind::Service,
            script_path: None,
        });
    }

    // 4. Docker Compose
    for compose_name in [
        "docker-compose.yml",
        "docker-compose.yaml",
        "compose.yml",
        "compose.yaml",
    ] {
        if file_names.contains(compose_name) {
            let compose_path = dir.join(compose_name);
            let text = fs::read_to_string(&compose_path).unwrap_or_default();
            let svc_type = if text.to_lowercase().contains("kafka") {
                ServiceType::Kafka
            } else {
                ServiceType::Docker
            };
            let compose_str = compose_path.to_string_lossy().into_owned();
            candidates.push(DiscoveredServiceCandidate {
                temp_id: format!("{}::compose", compose_str),
                name: format!("{} (Docker Compose)", folder_name),
                group: group_name.to_owned(),
                service_type: svc_type,
                command: format!("docker compose -f {} up", compose_name),
                cwd: dir_str.clone(),
                ports: None,
                source_file: compose_str,
                kind: ProcessKind::Service,
                script_path: None,
            });
            break;
        }
    }

    // 4b. Local scripts (.ps1, .sh, .zsh, .bat, .cmd) as one-off commands
    script_files.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, full_path) in &script_files {
        let full_str = full_path.to_string_lossy().into_owned();
        let stem = full_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(name.as_str());
        candidates.push(DiscoveredServiceCandidate {
            temp_id: format!("script::{}", full_str),
            name: stem.to_owned(),
            group: group_name.to_owned(),
            service_type: ServiceType::Shell,
            command: String::new(),
            cwd: dir_str.clone(),
            ports: None,
            source_file: full_str.clone(),
            kind: ProcessKind::Task,
            script_path: Some(full_str),
        });
    }

    // 5. Python Django
    if file_names.contains("manage.py") {
        let py_path = dir.join("manage.py");
        let py_str = py_path.to_string_lossy().into_owned();
        candidates.push(DiscoveredServiceCandidate {
            temp_id: format!("{}::django", py_str),
            name: format!("{} (Django)", folder_name),
            group: group_name.to_owned(),
            service_type: ServiceType::Python,
            command: if cfg!(windows) {
                "python manage.py runserver".to_owned()
            } else {
                "python3 manage.py runserver".to_owned()
            },
            cwd: dir_str,
            ports: Some(vec![8000]),
            source_file: py_str,
            kind: ProcessKind::Service,
            script_path: None,
        });
    }

    for sub in subdirs {
        walk(&sub, depth + 1, group_name, candidates);
    }
}
