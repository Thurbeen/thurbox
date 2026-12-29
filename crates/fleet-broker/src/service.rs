use std::collections::BTreeMap;

use fleet_api::grant::{GITHUB, Readiness};
use serde::Deserialize;
use url::{Host, Url};

const SECRET: &str = "{secret}";
const URL: &str = "{url}";
const HEADERS_OF_THE_CONNECTION: [&str; 6] = [
    "host",
    "content-length",
    "connection",
    "transfer-encoding",
    "expect",
    "upgrade",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrokerConfig {
    #[serde(default)]
    pub services: BTreeMap<String, ServiceConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceConfig {
    pub url: String,
    pub header: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl BrokerConfig {
    pub fn validate(&self) -> Result<(), String> {
        for (name, service) in &self.services {
            if name == GITHUB {
                return Err(format!(
                    "broker.services.{GITHUB}: this name is Fleet's own; choose another one"
                ));
            }
            fleet_api::grant::validate_service(name)
                .and_then(|()| service.validate())
                .map_err(|e| format!("broker.services.{name}: {e}"))?;
        }
        Ok(())
    }

    pub fn what_misses(&self, service: &str) -> Option<Readiness> {
        let why = self.find(service).err()?;
        Some(if service == GITHUB {
            Readiness::CannotBeUsed(why)
        } else {
            Readiness::SetupNeeded(why)
        })
    }

    pub fn find(&self, service: &str) -> Result<&ServiceConfig, String> {
        if service == GITHUB {
            return Err("the broker cannot sign in to GitHub yet".into());
        }
        self.services.get(service).ok_or_else(|| {
            format!(
                "the broker does not know the service {service}; describe it in the config, under [broker.services.{service}], and restart fleet up"
            )
        })
    }
}

impl ServiceConfig {
    pub fn validate(&self) -> Result<(), String> {
        self.base()?;
        self.header_parts()?;
        for (name, value) in &self.env {
            if name.to_ascii_uppercase().starts_with("FLEET_") {
                return Err(format!("env.{name}: FLEET_ names are Fleet's own"));
            }
            if value.contains(SECRET) {
                return Err(format!(
                    "env.{name}: the secret never goes in the environment; use {URL}"
                ));
            }
        }
        fleet_api::validate::validate_env(&self.env).map_err(|e| format!("env: {e}"))
    }

    pub fn base(&self) -> Result<Url, String> {
        let url = Url::parse(&self.url).map_err(|e| format!("url: {e}"))?;
        let on_this_machine = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        let encrypted = url.scheme() == "https";
        if !(encrypted || url.scheme() == "http" && on_this_machine) {
            return Err(
                "url: use https; plain http is only for an address of this machine, such as http://127.0.0.1:8080"
                    .into(),
            );
        }
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("url: give a scheme, a host and a path only".into());
        }
        Ok(url)
    }

    pub fn header_parts(&self) -> Result<(String, String), String> {
        let usage = || {
            format!(
                "header: use NAME: VALUE with one {SECRET}, such as Authorization: Bearer {SECRET}"
            )
        };
        let (name, value) = self.header.split_once(':').ok_or_else(usage)?;
        let is_token = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        let value = value.trim();
        let printable = value.chars().all(|c| c == ' ' || c.is_ascii_graphic());
        if name.is_empty()
            || !name.chars().all(is_token)
            || !printable
            || value.matches(SECRET).count() != 1
        {
            return Err(usage());
        }
        let name = name.to_ascii_lowercase();
        if HEADERS_OF_THE_CONNECTION.contains(&name.as_str()) {
            return Err(format!("header: {name} belongs to the connection"));
        }
        Ok((name, value.to_string()))
    }

    pub fn header_value(template: &str, secret: &str) -> zeroize::Zeroizing<String> {
        template.replace(SECRET, secret).into()
    }

    pub fn env_for(&self, address: &str) -> BTreeMap<String, String> {
        self.env
            .iter()
            .map(|(name, value)| (name.clone(), value.replace(URL, address)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(url: &str, header: &str) -> ServiceConfig {
        ServiceConfig {
            url: url.into(),
            header: header.into(),
            env: BTreeMap::new(),
        }
    }

    const BEARER: &str = "Authorization: Bearer {secret}";

    #[test]
    fn a_secret_goes_only_over_https_or_to_this_machine() {
        for good in [
            "https://api.example.com",
            "https://api.example.com/v1",
            "http://127.0.0.1:8080/v1",
            "http://[::1]:8080",
        ] {
            service(good, BEARER).validate().unwrap();
        }
        for bad in [
            "http://api.example.com",
            "http://localhost:80",
            "http://127.0.0.1.example.com",
            "ftp://127.0.0.1",
            "https://user@api.example.com",
            "https://api.example.com/?a=b",
            "api.example.com",
        ] {
            assert!(service(bad, BEARER).validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn the_header_carries_the_secret_once_and_is_not_the_connections() {
        for bad in [
            "Authorization",
            "Authorization: Bearer",
            "X: {secret}{secret}",
            "X Y: {secret}",
            "Host: {secret}",
            "X: {secret}\r\nY: z",
        ] {
            let bad = service("https://api.example.com", bad);
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_environment_holds_an_address_and_never_the_secret() {
        let mut shop = service("https://api.example.com", BEARER);
        shop.env.insert("SHOP_URL".into(), "{url}/v1".into());
        shop.validate().unwrap();
        assert_eq!(
            shop.env_for("http://127.0.0.1:5/p")["SHOP_URL"],
            "http://127.0.0.1:5/p/v1"
        );
        shop.env.insert("SHOP_TOKEN".into(), "{secret}".into());
        assert!(shop.validate().is_err());
        shop.env.clear();
        shop.env.insert("FLEET_TASK".into(), "x".into());
        assert!(shop.validate().is_err());
    }

    #[test]
    fn fleet_keeps_the_name_github() {
        let mut config = BrokerConfig::default();
        config
            .services
            .insert(GITHUB.into(), service("https://api.github.com", BEARER));
        assert!(config.validate().unwrap_err().contains("own"));
    }
}
