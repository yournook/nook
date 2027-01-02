use std::fs;
use std::path::Path;
use std::process::Command;

/// Writes a `nook.app` of a release, as `gui/apps/desktop/bundle.sh` makes it. Its program is a
/// script that only says the version, so the tests also run where there is no app.
pub fn write_app(app: &Path, version: &str) {
    let contents = app.join("Contents");
    for name in ["MacOS", "Resources"] {
        fs::create_dir_all(contents.join(name)).expect("the directory should be created");
    }
    let about = format!(
        "<plist version=\"1.0\">\n<dict>\n\
         \t<key>CFBundleIdentifier</key>\n\t<string>dev.yournook.nook</string>\n\
         \t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n\
         \t<key>NookRelease</key>\n\t<string>1</string>\n\
         </dict>\n</plist>\n"
    );
    fs::write(contents.join("Info.plist"), about).expect("the file should be written");
    let licenses = contents.join("Resources/THIRD-PARTY-LICENSES.txt");
    fs::write(licenses, "The licenses of the libraries\n").expect("the file should be written");
    // Not run from where it is written, for the reason in `write_executable`. It is one file,
    // because nook copies it.
    let script = contents.join("script");
    let text = format!("#!/bin/sh\n[ \"$*\" = --version ] && echo nook {version}\n");
    fs::write(&script, text).expect("the script should be written");
    let mut install = Command::new("install");
    install.args(["-m", "755"]).arg(&script);
    let installed = install.arg(contents.join("MacOS/nook")).status();
    assert!(installed.expect("install should run").success());
    fs::remove_file(script).expect("the script should be removed");
}
