use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};

pub fn all() -> Samples {
    let mistake =
        Some("~/.nook/nook.toml is not valid:\npull_request.merge: unknown key".to_owned());
    let responses = [None, mistake].map(|mistake| Response::SettingsChecked { mistake });
    Samples {
        requests: vec![Request::CheckSettings],
        responses: responses.into(),
        ..Samples::default()
    }
}
