//! Install flow: InstallAddon -> Probe -> InstallPreview -> ConfirmInstall.
//! Nothing is installed without the user's confirmation.

use std::time::Instant;

use duckly_model::{Parsed, ProviderDescriptor, RequestId, ResourceKind, Url};
use duckly_ports::{ProviderError, StoreOp};
use duckly_protocol::{ErrorCode, Event, InstallPreview, Level};

use super::addons::stored;
use crate::fanout::later;
use crate::{Effect, PendingInstall, ProviderEntry, State};

fn notice(level: Level, message: impl Into<String>) -> Effect {
    Effect::Emit(Event::Notice {
        level,
        message: message.into(),
    })
}

/// Trim, `stremio://` -> `https://`, drop the fragment, parse, allow only http(s).
pub(crate) fn normalize_url(input: &str) -> Result<Url, String> {
    let trimmed = input.trim();
    let text = match trimmed.strip_prefix("stremio://") {
        Some(rest) => format!("https://{rest}"),
        None => trimmed.to_string(),
    };
    let mut url = Url::parse(&text).map_err(|e| format!("not a valid URL: {e}"))?;
    url.set_fragment(None);
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(format!("unsupported scheme `{other}`")),
    }
}

pub(crate) fn install(state: &mut State, input: &str) -> Vec<Effect> {
    match normalize_url(input) {
        Err(message) => vec![notice(Level::Error, message)],
        Ok(url) => {
            let req = state.alloc_req();
            state.probes.insert(req, url.clone());
            vec![Effect::Probe { req, url }]
        }
    }
}

/// Stream signatures `(type, prefix)` of a descriptor, for overlap checks.
pub(crate) fn stream_signatures(desc: &ProviderDescriptor) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for cap in desc
        .capabilities
        .iter()
        .filter(|c| c.resource == ResourceKind::Stream)
    {
        let prefixes: Vec<String> = match &cap.id_prefixes {
            Some(list) if !list.is_empty() => list.clone(),
            _ => vec!["*".to_string()],
        };
        for ty in &cap.types {
            for prefix in &prefixes {
                out.push((ty.as_str().to_string(), prefix.clone()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Names as Stremio spells them.
fn resource_label(resource: &ResourceKind) -> String {
    match resource {
        ResourceKind::Catalog => "catalog".to_string(),
        ResourceKind::Meta => "meta".to_string(),
        ResourceKind::Stream => "stream".to_string(),
        ResourceKind::Subtitles => "subtitles".to_string(),
        ResourceKind::AddonCatalog => "addon_catalog".to_string(),
        ResourceKind::Unknown(name) => name.clone(),
    }
}

fn build_preview(
    state: &State,
    preview_id: u64,
    url: &Url,
    parsed: &Parsed<ProviderDescriptor>,
) -> InstallPreview {
    let desc = &parsed.value;
    let domain = url.host_str().unwrap_or("").to_string();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if state.providers.contains_key(&desc.id) {
        errors.push("this addon is already installed".to_string());
    }
    if domain.split('.').any(|label| label.starts_with("xn--")) {
        warnings.push(format!(
            "the domain `{domain}` uses international characters; check it is the one you expect"
        ));
    }
    if url.scheme() == "http" {
        warnings.push("the connection is not encrypted (http)".to_string());
    }
    if desc.flags.adult {
        warnings.push("the addon declares adult content".to_string());
    }
    if desc.flags.configuration_required {
        warnings.push("the addon must be configured before it works".to_string());
    }
    if !parsed.warnings.is_empty() {
        warnings.push(format!(
            "the manifest has {} malformed entries",
            parsed.warnings.len()
        ));
    }
    let mine = stream_signatures(desc);
    for entry in state.providers.values() {
        let shared = stream_signatures(&entry.descriptor)
            .into_iter()
            .any(|sig| mine.contains(&sig));
        if shared {
            warnings.push(format!(
                "offers the same streams as `{}`; set priority or disable one",
                entry.descriptor.name
            ));
        }
    }

    let mut resources: Vec<String> = desc
        .capabilities
        .iter()
        .map(|c| resource_label(&c.resource))
        .collect();
    resources.dedup();
    let mut types: Vec<String> = desc
        .capabilities
        .iter()
        .flat_map(|c| c.types.iter().map(|t| t.as_str().to_string()))
        .collect();
    types.sort();
    types.dedup();

    InstallPreview {
        preview_id,
        provider: desc.id.clone(),
        name: desc.name.clone(),
        version: desc.version.clone(),
        domain,
        resources,
        types,
        errors,
        warnings,
    }
}

pub(crate) fn probed(
    state: &mut State,
    req: RequestId,
    result: Result<Parsed<ProviderDescriptor>, ProviderError>,
    now: Instant,
) -> Vec<Effect> {
    let Some(url) = state.probes.remove(&req) else {
        return Vec::new();
    };
    let parsed = match result {
        Ok(parsed) => parsed,
        Err(error) => {
            // `detail` is redacted by contract; the URL itself is never printed.
            return vec![notice(
                Level::Error,
                format!("could not load the addon: {}", error.detail),
            )];
        }
    };
    state.next_preview = state.next_preview.wrapping_add(1);
    let preview_id = state.next_preview;
    let preview = build_preview(state, preview_id, &url, &parsed);
    state.previews.insert(
        preview_id,
        PendingInstall {
            descriptor: parsed.value,
            url,
            expires: later(now, state.cfg.preview_ttl),
            errors: preview.errors.clone(),
        },
    );
    vec![Effect::Emit(Event::InstallPreview(preview))]
}

pub(crate) fn confirm(state: &mut State, preview_id: u64, now: Instant) -> Vec<Effect> {
    let Some(pending) = state.previews.remove(&preview_id) else {
        return vec![notice(
            Level::Error,
            format!("{:?}: unknown preview", ErrorCode::NotFound),
        )];
    };
    if now > pending.expires {
        return vec![notice(Level::Error, "the preview expired; install again")];
    }
    if let Some(error) = pending.errors.first() {
        return vec![notice(Level::Error, error.clone())];
    }
    let id = pending.descriptor.id.clone();
    let entry = ProviderEntry {
        descriptor: pending.descriptor,
        transport_url: pending.url.to_string(),
        enabled: true,
        position: u32::try_from(state.providers.len()).unwrap_or(u32::MAX),
    };
    let saved = stored(&entry);
    state.providers.insert(id.clone(), entry);
    state.touch_addons();
    vec![
        Effect::Persist(StoreOp::UpsertProvider(saved.clone())),
        Effect::RegisterProvider(saved),
        Effect::Emit(Event::AddonInstalled(id)),
    ]
}

/// Drops previews nobody confirmed in time.
pub(crate) fn expire_previews(state: &mut State, now: Instant) {
    state.previews.retain(|_, p| now <= p.expires);
}
