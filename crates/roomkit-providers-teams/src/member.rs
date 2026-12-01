//! A member of a Teams conversation: Python's `TeamsMember`, as Python's
//! `_account_to_member` reads it of the roster's `TeamsChannelAccount`.

use roomkit_providers_client::delivery::python_str;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A member of a Teams chat or channel: Python's `TeamsMember`, the
/// roster's fields as plain text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamsMember {
    /// The member's Bot Framework id (`29:...` for an Azure AD user).
    pub teams_user_id: String,
    /// The member's Azure AD object id; none for an anonymous joiner.
    pub aad_object_id: Option<String>,
    /// The member's name as Teams shows it.
    pub name: String,
    /// The member's email, when the roster gives it.
    pub email: Option<String>,
    /// The member's Azure AD user principal name.
    pub user_principal_name: Option<String>,
    /// The member's role in Teams, as the roster's `userRole` names it
    /// (`user`, `guest`...), if known.
    pub role: Option<String>,
}

/// The member an account of the roster is, read as msrest reads a
/// `TeamsChannelAccount` (each member a text, as Python's `str()` writes
/// one) and as `_account_to_member` keeps it: an empty text is none.
pub(crate) fn member_of(account: &Map<String, Value>) -> TeamsMember {
    let text = |name: &str| {
        let value = account.get(name).filter(|value| !value.is_null());
        value.map(python_str).filter(|text| !text.is_empty())
    };
    TeamsMember {
        teams_user_id: text("id").unwrap_or_default(),
        aad_object_id: text("aadObjectId"),
        name: text("name").unwrap_or_default(),
        email: text("email"),
        user_principal_name: text("userPrincipalName"),
        role: text("userRole"),
    }
}
