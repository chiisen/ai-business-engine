async fn save_layout(
    axum::Json(body): axum::Json<serde_json::Value>,
) -> Result<String, axum::http::StatusCode> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let error = axum::http::StatusCode::CONFLICT;
    let mut child = Command::new(std::env::var_os("BUILDER").ok_or(error)?)
        .arg("studio-save")
        .current_dir(std::env::var_os("PROJECT").ok_or(error)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| error)?;
    child
        .stdin
        .take()
        .ok_or(error)?
        .write_all(body.to_string().as_bytes())
        .map_err(|_| error)?;
    let result = child.wait_with_output().map_err(|_| error)?;
    if !result.status.success() {
        return Err(error);
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_string())
}
