//! What the RCS providers' results are made of (RFC Appendix A.7).

use roomkit::providers::rcs::RcsDeliveryResult;
use roomkit_core::model::ProviderResult;

/// `result` as an RCS send answers it, carried over RCS with no fallback:
/// what Python's `handle_http_error(..., result_cls=RCSDeliveryResult)` and
/// `RCSDeliveryResult(success=False, error=...)` build, `channel_used` and
/// `fallback` at their defaults.
#[must_use]
pub fn rcs_result(result: ProviderResult) -> RcsDeliveryResult {
    RcsDeliveryResult {
        provider_message_id: result.provider_message_id,
        error: result.error,
        metadata: result.metadata,
        ..RcsDeliveryResult::new(result.success)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_result_is_carried_over_rcs_with_no_fallback() {
        let failed = ProviderResult {
            error: Some("twilio_21211".to_owned()),
            metadata: roomkit_core::model::Metadata::from_iter([(
                "message".to_owned(),
                json!("Not a number."),
            )]),
            ..ProviderResult::new(false)
        };
        let written = serde_json::to_value(rcs_result(failed)).unwrap();
        assert_eq!(
            written,
            json!({
                "success": false, "provider_message_id": null, "error": "twilio_21211",
                "metadata": {"message": "Not a number."}, "channel_used": "rcs",
                "fallback": false
            })
        );
    }
}
