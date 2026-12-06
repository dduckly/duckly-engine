//! Developer CLI for duckly. For now a scratch pad that exercises the adapters.

use duckly_model::{FailureKind, NetErrorKind, Phase, PolicyViolation};
use duckly_ports::{ProviderError, TransportError};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let transport_errors = [
        TransportError::Timeout(Phase::FirstByte),
        TransportError::Network(NetErrorKind::Dns),
        TransportError::Blocked(PolicyViolation::PrivateAddress),
        TransportError::TooLarge { limit: 1_048_576 },
    ];

    for error in transport_errors {
        let provider_error = ProviderError::from(error);
        println!(
            "{:?} | {} | counts against health: {}",
            provider_error.kind,
            provider_error,
            provider_error.kind.counts_against_health()
        );
    }

    for kind in [
        FailureKind::HttpStatus(503),
        FailureKind::HttpStatus(404),
        FailureKind::Cancelled,
    ] {
        println!("{kind:?} -> {}", kind.counts_against_health());
    }

    let timeout = FailureKind::Timeout {
        phase: Phase::Overall,
    };
    println!("{}", serde_json::to_string(&timeout)?);

    Ok(())
}
