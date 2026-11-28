//! UDS Negative Response Codes (ISO 14229-1 Annex A).
//!
//! When an ECU rejects a request, it responds with `0x7F <sid> <nrc>`.
//! The NRC byte tells you why. Some NRCs are universally meaningful
//! (e.g. `0x11` serviceNotSupported); others are service-specific.

/// Symbolic names and descriptions for the NRCs we encounter in practice.
pub struct Nrc;

impl Nrc {
    /// `0x10` — generalReject. Catch-all "won't do it" with no specific cause.
    pub const GENERAL_REJECT: u8 = 0x10;
    /// `0x11` — serviceNotSupported. The ECU doesn't implement this service
    /// at all. Returned by BMS / sensor nodes when asked for 0x19.
    pub const SERVICE_NOT_SUPPORTED: u8 = 0x11;
    /// `0x12` — subFunctionNotSupported.
    pub const SUB_FUNCTION_NOT_SUPPORTED: u8 = 0x12;
    /// `0x13` — incorrectMessageLengthOrInvalidFormat.
    pub const INCORRECT_MESSAGE_LENGTH: u8 = 0x13;
    /// `0x14` — responseTooLong.
    pub const RESPONSE_TOO_LONG: u8 = 0x14;
    /// `0x21` — busyRepeatRequest. Try again later.
    pub const BUSY_REPEAT_REQUEST: u8 = 0x21;
    /// `0x22` — conditionsNotCorrect. State-dependent refusal.
    pub const CONDITIONS_NOT_CORRECT: u8 = 0x22;
    /// `0x24` — requestSequenceError.
    pub const REQUEST_SEQUENCE_ERROR: u8 = 0x24;
    /// `0x25` — noResponseFromSubnetComponent. Gateway couldn't reach the
    /// target on its internal bus.
    pub const NO_RESPONSE_FROM_SUBNET_COMPONENT: u8 = 0x25;
    /// `0x31` — requestOutOfRange. The DID/identifier doesn't exist on this ECU.
    pub const REQUEST_OUT_OF_RANGE: u8 = 0x31;
    /// `0x33` — securityAccessDenied. Need to do `0x27` unlock first.
    pub const SECURITY_ACCESS_DENIED: u8 = 0x33;
    /// `0x35` — invalidKey. Used `0x27` but the response key was wrong.
    pub const INVALID_KEY: u8 = 0x35;
    /// `0x36` — exceededNumberOfAttempts. Too many wrong keys; ECU locks out.
    pub const EXCEEDED_NUMBER_OF_ATTEMPTS: u8 = 0x36;
    /// `0x37` — requiredTimeDelayNotExpired. Wait out the lockout before retry.
    pub const REQUIRED_TIME_DELAY_NOT_EXPIRED: u8 = 0x37;
    /// `0x7E` — subFunctionNotSupportedInActiveSession.
    pub const SUB_FUNCTION_NOT_SUPPORTED_IN_ACTIVE_SESSION: u8 = 0x7E;
    /// `0x7F` — serviceNotSupportedInActiveSession. The service exists but
    /// the current session doesn't allow it (commonly seen when an ECU
    /// requires extended session for things you tried in default).
    pub const SERVICE_NOT_SUPPORTED_IN_ACTIVE_SESSION: u8 = 0x7F;
    /// `0x78` — requestCorrectlyReceivedResponsePending. Not actually a
    /// failure — the ECU is asking for more time. The caller should keep
    /// waiting for the real response; this is *not* the final response.
    pub const REQUEST_CORRECTLY_RECEIVED_RESPONSE_PENDING: u8 = 0x78;
}

/// A short human-readable label for an NRC value.
pub fn nrc_name(nrc: u8) -> &'static str {
    match nrc {
        Nrc::GENERAL_REJECT => "generalReject",
        Nrc::SERVICE_NOT_SUPPORTED => "serviceNotSupported",
        Nrc::SUB_FUNCTION_NOT_SUPPORTED => "subFunctionNotSupported",
        Nrc::INCORRECT_MESSAGE_LENGTH => "incorrectMessageLengthOrInvalidFormat",
        Nrc::RESPONSE_TOO_LONG => "responseTooLong",
        Nrc::BUSY_REPEAT_REQUEST => "busyRepeatRequest",
        Nrc::CONDITIONS_NOT_CORRECT => "conditionsNotCorrect",
        Nrc::REQUEST_SEQUENCE_ERROR => "requestSequenceError",
        Nrc::NO_RESPONSE_FROM_SUBNET_COMPONENT => "noResponseFromSubnetComponent",
        Nrc::REQUEST_OUT_OF_RANGE => "requestOutOfRange",
        Nrc::SECURITY_ACCESS_DENIED => "securityAccessDenied",
        Nrc::INVALID_KEY => "invalidKey",
        Nrc::EXCEEDED_NUMBER_OF_ATTEMPTS => "exceededNumberOfAttempts",
        Nrc::REQUIRED_TIME_DELAY_NOT_EXPIRED => "requiredTimeDelayNotExpired",
        Nrc::REQUEST_CORRECTLY_RECEIVED_RESPONSE_PENDING => {
            "requestCorrectlyReceivedResponsePending"
        }
        Nrc::SUB_FUNCTION_NOT_SUPPORTED_IN_ACTIVE_SESSION => {
            "subFunctionNotSupportedInActiveSession"
        }
        Nrc::SERVICE_NOT_SUPPORTED_IN_ACTIVE_SESSION => "serviceNotSupportedInActiveSession",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_for_common_nrcs() {
        assert_eq!(nrc_name(0x11), "serviceNotSupported");
        assert_eq!(nrc_name(0x78), "requestCorrectlyReceivedResponsePending");
        assert_eq!(nrc_name(0xAB), "unknown");
    }
}
