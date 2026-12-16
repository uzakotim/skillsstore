use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use tauri::Manager;

// ─── DocklingProcess State ─────────────────────────────────────────────────────

fn find_free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .unwrap_or(48484)
}

pub struct DocklingProcess {
    pub child: Arc<Mutex<Option<Child>>>,
    pub port: u16,
}

impl DocklingProcess {
    pub fn new() -> Self {
        Self {
            child: Arc::new(Mutex::new(None)),
            port: find_free_port(),
        }
    }
}

// ─── Start / Stop ─────────────────────────────────────────────────────────────

fn sidecar_binary_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "dockling.exe"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "dockling"
    }
}

fn find_bundled_sidecar(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    let resource_dir = app.path().resource_dir().ok()?;
    let candidate = resource_dir.join("dockling").join(sidecar_binary_name());
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

fn find_dev_python(backend_dir: &std::path::Path) -> std::path::PathBuf {
    #[cfg(target_os = "windows")]
    {
        let venv_python = backend_dir.join(".venv").join("Scripts").join("python.exe");
        if venv_python.is_file() {
            return venv_python;
        }
        std::path::PathBuf::from("python")
    }

    #[cfg(not(target_os = "windows"))]
    {
        for name in ["python3.10", "python3"] {
            let venv_python = backend_dir.join(".venv").join("bin").join(name);
            if venv_python.is_file() {
                return venv_python;
            }
        }
        std::path::PathBuf::from("python3.10")
    }
}

fn apply_platform_flags(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

pub fn start_dockling(app: tauri::AppHandle) {
    let port = app.state::<DocklingProcess>().port;
    std::thread::spawn(move || {
        let mut cmd = if let Some(sidecar) = find_bundled_sidecar(&app) {
            println!(
                "[Dockling] Starting bundled sidecar {} on port {}",
                sidecar.display(),
                port
            );
            let mut c = Command::new(&sidecar);
            if let Some(parent) = sidecar.parent() {
                c.current_dir(parent);
            }
            c
        } else {
            let backend_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("dockling_backend");
            let script = backend_dir.join("main.py");
            if !script.is_file() {
                eprintln!(
                    "[Dockling] Neither bundled sidecar nor backend script found: {}",
                    script.display()
                );
                return;
            }

            let python = find_dev_python(&backend_dir);
            println!(
                "[Dockling] Starting {} with {} on port {}",
                script.display(),
                python.display(),
                port
            );
            let mut py_cmd = Command::new(&python);
            py_cmd.arg(&script).current_dir(&backend_dir);
            py_cmd
        };

        let port_str = port.to_string();
        cmd.args(["--port", &port_str])
            .env("DOCKLING_PORT", &port_str)
            .stdin(Stdio::null());
        apply_platform_flags(&mut cmd);

        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!("[Dockling] Failed to start backend process: {}", e);
                return;
            }
        };

        app.state::<DocklingProcess>()
            .child
            .lock()
            .unwrap()
            .replace(child);
        println!("[Dockling] Backend process started.");
    });
}

pub fn stop_dockling(state: &DocklingProcess) {
    if let Ok(mut guard) = state.child.lock() {
        if let Some(child) = guard.take() {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            println!("[Dockling] Backend stopped.");
        }
    }
}

// ─── Tauri Commands ───────────────────────────────────────────────────────────

#[derive(serde::Serialize)]
struct ConvertRequest {
    path: String,
}

#[derive(serde::Deserialize)]
struct ConvertResponse {
    markdown: String,
}

#[derive(serde::Serialize)]
struct EnhancePromptRequest {
    prompt: String,
    max_synonyms_per_word: u32,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct EnhancePromptResponse {
    pub original_prompt: String,
    pub enhanced_prompt: String,
    pub keywords: Vec<String>,
}

async fn post_with_retry<T: serde::Serialize>(
    url: &str,
    payload: &T,
    port: u16,
    request_timeout_secs: u64,
    max_wait_secs: u64,
) -> Result<reqwest::Response, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(request_timeout_secs))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let max_attempts = (max_wait_secs * 2).max(1);
    let mut last_error = None;
    for attempt in 0..max_attempts {
        match client.post(url).json(payload).send().await {
            Ok(result) => return Ok(result),
            Err(error) if error.is_connect() && attempt + 1 < max_attempts => {
                last_error = Some(error);
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            Err(error) => {
                last_error = Some(error);
                break;
            }
        }
    }

    #[cfg(target_os = "windows")]
    let setup_hint = "Run dockling_backend\\setup.bat to build the dockling sidecar binary.";
    #[cfg(not(target_os = "windows"))]
    let setup_hint = "Run dockling_backend/setup.sh to build the dockling sidecar binary.";
    Err(format!(
        "Failed to reach Docling backend at 127.0.0.1:{} after {} seconds: {}. {}",
        port,
        max_wait_secs,
        last_error
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown connection error".into()),
        setup_hint
    ))
}

#[tauri::command]
pub fn get_dockling_port(state: tauri::State<'_, DocklingProcess>) -> u16 {
    state.port
}

#[tauri::command]
pub async fn convert_pdf_to_markdown(
    path: String,
    state: tauri::State<'_, DocklingProcess>,
) -> Result<String, String> {
    let port = state.port;
    let convert_url = format!("http://127.0.0.1:{}/convert", port);
    let response = post_with_retry(&convert_url, &ConvertRequest { path }, port, 300, 60).await?;

    let status = response.status();
    if status.is_success() {
        let body: ConvertResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse dockling response: {}", e))?;
        Ok(body.markdown)
    } else {
        let text = response
            .text()
            .await
            .unwrap_or_else(|_| format!("HTTP {}", status));
        Err(format!("Dockling backend error ({}): {}", status, text))
    }
}

#[tauri::command]
pub async fn enhance_prompt(
    prompt: String,
    max_synonyms_per_word: Option<u32>,
    state: tauri::State<'_, DocklingProcess>,
) -> Result<EnhancePromptResponse, String> {
    let port = state.port;
    let enhance_url = format!("http://127.0.0.1:{}/enhance-prompt", port);
    let payload = EnhancePromptRequest {
        prompt,
        max_synonyms_per_word: max_synonyms_per_word.unwrap_or(2),
    };
    let response = post_with_retry(&enhance_url, &payload, port, 30, 30).await?;

    let status = response.status();
    if status.is_success() {
        response
            .json::<EnhancePromptResponse>()
            .await
            .map_err(|e| format!("Failed to parse enhance-prompt response: {}", e))
    } else {
        let text = response
            .text()
            .await
            .unwrap_or_else(|_| format!("HTTP {}", status));
        Err(format!(
            "Dockling enhance-prompt error ({}): {}",
            status, text
        ))
    }
}
