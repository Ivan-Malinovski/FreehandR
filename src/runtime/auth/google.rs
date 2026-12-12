//! Application Default Credentials stay in Google's store. Only the SDK's in-memory credential
//! provider is reused across requests. Drop it on a 401 to force the next token exchange.
use super::AuthError;
use crate::util;
use google_cloud_auth::credentials::{self, AccessTokenCredentials};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::runtime::Runtime;

pub const LOGIN: &str = "Not signed in to Google Cloud. Run `gcloud auth application-default login`.";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const NETWORK: &str = "Google's sign-in service could not be reached.";
const REFRESH: &str = "The Google sign-in could not be refreshed. Run `gcloud auth application-default login`.";

fn named(variable: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(variable).filter(|v| !v.is_empty())?;
    let path = PathBuf::from(raw);
    Some(match path.strip_prefix("~") {
        Ok(suffix) => util::home_dir().join(suffix),
        Err(_) => path,
    })
}

fn credentials_file() -> Option<PathBuf> {
    if let Some(p) = named("GOOGLE_APPLICATION_CREDENTIALS") {
        return Some(p);
    }
    let base = named("CLOUDSDK_CONFIG").unwrap_or_else(|| util::home_dir().join(".config/gcloud"));
    let path = base.join("application_default_credentials.json");
    path.is_file().then_some(path)
}

/// Checking readiness must not acquire an access token or contact a metadata server.
pub fn problem() -> Option<String> {
    match credentials_file() {
        None => Some(LOGIN.into()),
        Some(f) if !f.is_file() => {
            Some(format!("GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.", f.display()))
        }
        _ => None,
    }
}

fn load(path: Option<&Path>) -> Result<AccessTokenCredentials, AuthError> {
    // Freehand also honors CLOUDSDK_CONFIG and ~/ paths, which are not resolved by the default Rust builder.
    let result = if let Some(p) = path {
        let adc = util::read_json(p).map_err(|_| AuthError::NeedLogin(LOGIN.into()))?;
        match adc["type"].as_str() {
            Some("authorized_user") => {
                credentials::user_account::Builder::new(adc).with_scopes([SCOPE]).build_access_token_credentials()
            }
            Some("service_account") => credentials::service_account::Builder::new(adc)
                .with_access_specifier(credentials::service_account::AccessSpecifier::from_scopes([SCOPE]))
                .build_access_token_credentials(),
            Some("external_account") => {
                credentials::external_account::Builder::new(adc).with_scopes([SCOPE]).build_access_token_credentials()
            }
            Some("impersonated_service_account") => {
                credentials::impersonated::Builder::new(adc).with_scopes([SCOPE]).build_access_token_credentials()
            }
            Some("external_account_authorized_user") => {
                credentials::external_account_authorized_user::Builder::new(adc).build_access_token_credentials()
            }
            _ => return Err(AuthError::NeedLogin(LOGIN.into())),
        }
    } else {
        credentials::Builder::default().with_scopes([SCOPE]).build_access_token_credentials()
    };
    result.map_err(|_| AuthError::NeedLogin(LOGIN.into()))
}

struct Source {
    path: Option<PathBuf>,
    runtime: Runtime,
    provider: AccessTokenCredentials,
}

pub fn token(force_refresh: bool) -> Result<String, AuthError> {
    static SOURCE: Mutex<Option<Source>> = Mutex::new(None);
    let path = credentials_file();
    let mut slot = SOURCE.lock().unwrap_or_else(|e| e.into_inner());
    if force_refresh || slot.as_ref().is_none_or(|s| s.path != path) {
        *slot = None;
        // The SDK's signing key loader expects rustls to have initialized its process provider.
        // Building a client selects the same TLS implementation as Freehand's HTTP transport.
        let _ = rustls::ClientConfig::builder();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| AuthError::Temporary(NETWORK.into()))?;
        let provider = {
            let _guard = runtime.enter();
            load(path.as_deref())?
        };
        *slot = Some(Source { path, runtime, provider });
    }
    let source = slot.as_ref().unwrap();
    let result = source
        .runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(60), source.provider.access_token()).await });
    match result {
        Ok(Ok(value)) if !value.token.is_empty() => Ok(value.token),
        Err(_) => Err(AuthError::Temporary(NETWORK.into())),
        Ok(Err(e)) if e.is_transient() => Err(AuthError::Temporary(NETWORK.into())),
        _ => {
            *slot = None;
            Err(AuthError::NeedLogin(REFRESH.into()))
        }
    }
}
