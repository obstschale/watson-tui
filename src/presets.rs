use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Preset {
    pub project: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl Preset {
    pub fn display(&self) -> String {
        if self.tags.is_empty() {
            self.project.clone()
        } else {
            format!("{} +{}", self.project, self.tags.join(" +"))
        }
    }

    pub fn start(&self) {
        let mut cmd = Command::new("watson");
        cmd.arg("start").arg(&self.project);
        for tag in &self.tags {
            cmd.arg(format!("+{}", tag));
        }
        let _ = cmd.output();
    }
}

fn presets_path() -> PathBuf {
    dirs::home_dir()
        .map(|home| home.join(".config/watson-tui/presets.json"))
        .unwrap_or_else(|| PathBuf::from("presets.json"))
}

pub fn load_presets() -> Vec<Preset> {
    let path = presets_path();
    if let Ok(data) = fs::read_to_string(&path) {
        if let Ok(presets) = serde_json::from_str::<Vec<Preset>>(&data) {
            return presets;
        }
    }
    Vec::new()
}
