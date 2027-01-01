use nook_app_link::{Invitation, PrivateKey, Rights, pair};

use crate::Problem;
use crate::rights::explain;

/// The key of this device. Whoever has it can do what this device may do, so the app keeps it in
/// the Keychain and nowhere else.
#[uniffi::export]
pub fn new_key() -> Result<Vec<u8>, Problem> {
    Ok(PrivateKey::generate()?.as_bytes().to_vec())
}

/// What a code says before it is used. Any app and any page can open such a link, so the app asks
/// the person first.
#[derive(uniffi::Record)]
pub struct Invite {
    pub computer: String,
    pub rights: String,
    pub explanation: String,
}

/// Returns at once and connects to nothing.
#[uniffi::export]
pub fn read_code(link: &str) -> Result<Invite, Problem> {
    let invitation: Invitation = link.trim().parse()?;
    let rights: Rights = invitation.rights();
    Ok(Invite {
        computer: invitation.computer_name().to_owned(),
        rights: rights.name().to_owned(),
        explanation: explain(rights),
    })
}

/// A paired computer. It has no secret.
#[derive(uniffi::Record)]
pub struct Paired {
    /// The same after it was paired again.
    pub id: String,
    pub name: String,
    /// For [`Computer::open`](crate::computer::Computer::open).
    pub record: String,
}

/// Uses the code up. It blocks for some seconds.
#[uniffi::export]
pub fn use_code(link: &str, key: &[u8], device_name: &str) -> Result<Paired, Problem> {
    let invitation: Invitation = link.trim().parse()?;
    let record = pair(&invitation, &PrivateKey::from_bytes(key)?, device_name)?;
    Ok(Paired {
        id: record.key.to_string(),
        name: record.name.clone(),
        record: crate::computer::text_of(&record),
    })
}
