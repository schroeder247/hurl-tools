//! Profile listing command.

use crate::config::HurlConfig;
use anyhow::Result;

/// List available profiles from settings.json.
pub fn list_profiles() -> Result<()> {
    let config = HurlConfig::load()?;

    if config.profiles.is_empty() {
        println!("No profiles defined.");
        println!("\nTo add profiles, create .hurl/settings.json with:");
        println!(
            r#"{{
  "profiles": {{
    "dev": {{
      "variables": {{ "host": "http://localhost:3000" }}
    }},
    "prod": {{
      "variables": {{ "host": "https://api.example.com" }}
    }}
  }}
}}"#
        );
        return Ok(());
    }

    println!("Available profiles:\n");
    for (name, profile) in &config.profiles {
        print!("  {} ", name);
        if !profile.variables.is_empty() {
            let vars: Vec<&str> = profile.variables.keys().map(|s| s.as_str()).collect();
            print!("(variables: {})", vars.join(", "));
        }
        if profile.insecure {
            print!(" [insecure]");
        }
        println!();
    }

    println!("\nUsage: hurl-tools run --profile <name> <file.hurl>");

    Ok(())
}

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use crate::config::HurlConfig;

    #[test]
    fn empty_profiles_display() {
        let config = HurlConfig::default();
        assert!(config.profiles.is_empty());
    }

    #[test]
    fn profiles_from_json() {
        let json = r#"{"profiles":{"dev":{"variables":{"host":"http://localhost"},"insecure":true},"prod":{"variables":{"host":"https://api.example.com"}}}}"#;
        let config: HurlConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.profiles.len(), 2);
        assert!(config.profiles.contains_key("dev"));
        assert!(config.profiles.contains_key("prod"));
        assert!(config.profiles["dev"].insecure);
        assert!(!config.profiles["prod"].insecure);
    }
}
