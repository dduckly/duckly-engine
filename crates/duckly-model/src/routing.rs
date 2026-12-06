//! Routing: may this provider receive this request?

use serde::{Deserialize, Serialize};

use crate::{Capability, ContentType, ProviderDescriptor, ResourceKind};

/// Why a provider was not asked. This is not a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NotEligibleReason {
    /// The provider does not serve this content type.
    TypeMismatch,
    /// The id does not start with any accepted prefix.
    PrefixMismatch,
    /// The provider does not serve this resource at all.
    NoSuchResource,
    /// The user disabled the provider (decided by the reducer, not by `eligible`).
    Disabled,
}

/// Answer of the routing check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Eligibility {
    /// The provider may receive the request.
    Eligible,
    /// The provider must not receive it, for this reason.
    NotEligible(NotEligibleReason),
}

impl Eligibility {
    /// True for `Eligible`.
    pub fn is_eligible(&self) -> bool {
        matches!(self, Self::Eligible)
    }
}

/// Result of checking one capability.
enum Check {
    Fits,
    WrongType,
    WrongPrefix,
}

fn check(cap: &Capability, res: &ResourceKind, ty: &ContentType, id: &str) -> Check {
    if !cap.types.contains(ty) {
        return Check::WrongType;
    }
    // Catalogs are discovered by role, so prefixes do not apply to them.
    if *res == ResourceKind::Catalog {
        return Check::Fits;
    }
    match &cap.id_prefixes {
        Some(prefixes)
            if !prefixes.is_empty() && !prefixes.iter().any(|p| id.starts_with(p.as_str())) =>
        {
            Check::WrongPrefix
        }
        _ => Check::Fits,
    }
}

/// Decides whether `desc` may receive a request for resource `res`,
/// content type `ty` and id `id`.
pub fn eligible(
    desc: &ProviderDescriptor,
    res: &ResourceKind,
    ty: &ContentType,
    id: &str,
) -> Eligibility {
    let mut reason: Option<NotEligibleReason> = None;

    for cap in desc.capabilities.iter().filter(|c| &c.resource == res) {
        match check(cap, res, ty, id) {
            Check::Fits => return Eligibility::Eligible,
            // A prefix miss is more specific than a type miss, so it wins.
            Check::WrongPrefix => reason = Some(NotEligibleReason::PrefixMismatch),
            Check::WrongType => {
                if reason.is_none() {
                    reason = Some(NotEligibleReason::TypeMismatch);
                }
            }
        }
    }

    Eligibility::NotEligible(reason.unwrap_or(NotEligibleReason::NoSuchResource))
}
