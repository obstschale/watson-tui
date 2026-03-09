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

pub struct GoalConfig {
    pub daily_goal_hours: f64,
    pub weekly_goal_hours: f64,
}

impl Default for GoalConfig {
    fn default() -> Self {
        Self {
            daily_goal_hours: 8.0,
            weekly_goal_hours: 40.0,
        }
    }
}

#[derive(Debug, serde::Deserialize)]
struct ConfigFile {
    #[serde(default)]
    presets: Vec<Preset>,
    #[serde(default = "default_daily_goal")]
    daily_goal_hours: f64,
    #[serde(default = "default_weekly_goal")]
    weekly_goal_hours: f64,
}

fn default_daily_goal() -> f64 {
    8.0
}
fn default_weekly_goal() -> f64 {
    40.0
}

fn presets_path() -> PathBuf {
    dirs::home_dir()
        .map(|home| home.join(".config/watson-tui/presets.json"))
        .unwrap_or_else(|| PathBuf::from("presets.json"))
}

pub fn load_config() -> (Vec<Preset>, GoalConfig) {
    let path = presets_path();
    let data = match fs::read_to_string(&path) {
        Ok(data) => data,
        Err(_) => return (Vec::new(), GoalConfig::default()),
    };

    // Try object format first: { "presets": [...], "daily_goal_hours": 8, ... }
    if let Ok(config) = serde_json::from_str::<ConfigFile>(&data) {
        return (
            config.presets,
            GoalConfig {
                daily_goal_hours: config.daily_goal_hours,
                weekly_goal_hours: config.weekly_goal_hours,
            },
        );
    }

    // Fall back to plain array format: [{ "project": "...", "tags": [...] }, ...]
    if let Ok(presets) = serde_json::from_str::<Vec<Preset>>(&data) {
        return (presets, GoalConfig::default());
    }

    (Vec::new(), GoalConfig::default())
}
