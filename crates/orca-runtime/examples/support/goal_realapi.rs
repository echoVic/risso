use std::collections::HashMap;

pub fn load_api_key() -> Option<String> {
    if let Some(key) = orca_core::config::file::environment_api_key() {
        return Some(key);
    }
    let auth_path = orca_core::config::file::auth_path()?;
    let content = std::fs::read_to_string(auth_path).ok()?;
    let auth: HashMap<String, String> = serde_json::from_str(&content).ok()?;
    auth.get("DEEPSEEK_API_KEY")
        .filter(|key| !key.is_empty())
        .cloned()
}
