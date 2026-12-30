use super::*;
use crate::msg;

/// Folders of this computer. Has a name and a look like a service, but nothing to sign in
/// to, so it is not in the list of services.
pub(super) static SERVICE: Service = Service {
    key: "local",
    // the title is translated: see Platform::title
    title: "Local folders",
    site: "",
    name_prefix: "",
    community_prefix: "",
    link_base: "",
    feeds: &[Feed { source: Source::LOCAL_FOLDERS, title: msg!(local.title) }],
    sign_in: &[],
    look: Look { logo: FOLDER, color: 0x4B5563, scale: 0.56, sign: 14. },
    feeds_of: msg!(brand.other_feeds),
    feeds_line: msg!(brand.other_feeds),
    nsfw: msg!(brand.other_feeds),
    skipped: None,
};

/// A folder (Lucide).
const FOLDER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>"##;
