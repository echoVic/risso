use std::process::Command;

pub fn remove_brand_env(command: &mut Command) {
    for variable in ["SHELL", "MODE", "API_KEY", "BASE_URL", "MODEL"] {
        command
            .env_remove(format!("RISSO_{variable}"))
            .env_remove(format!("ORCA_{variable}"));
    }
}
