//! The address of a repository to clone, as the user has typed or pasted it. The box checks it while it is typed, and the backend again.
//!
//! Git takes much more for an address, such as `ext::sh -c …`, which runs a command, or a folder of this computer. Here only the three forms
//! count that lead to a server and that Git protects.

/// The address without the spaces around it, and the name for its folder, which is empty if it has none that can be used. Or why it is not
/// taken. That sentence never repeats the address, because a password can be in it.
pub fn clone_address(typed: &str) -> Result<(&str, &str), &'static str> {
    const OTHER: &str = "Use an address that begins with https:// or ssh://, or one like user@host:path.";
    const PASSWORD: &str =
        "Leave the password out of the address, and the : before it. Git asks your credential helper for it.";
    let address = typed.trim();
    if address.is_empty() {
        return Err("Paste the address of a repository.");
    }
    if address.len() > 2000 {
        return Err("This address is too long.");
    }
    if address.contains(char::is_control) {
        return Err("This address has a character in it that cannot be seen. Type it again.");
    }
    let is_bad = |part: &str| part.is_empty() || part.starts_with('-') || part.contains(char::is_whitespace);
    let of_url = address.strip_prefix("https://").or_else(|| address.strip_prefix("ssh://"));
    // The user, the server, and where the repository is there.
    let (user, host, path) = if let Some(rest) = of_url {
        // Also where Git would see the end of the server: it would show the rest of a password that has a `/` or an `@` in it.
        if rest.rsplit_once('@').is_some_and(|(before, _)| before.contains(':')) {
            return Err(PASSWORD);
        }
        let (server, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let (user, host) = server.rsplit_once('@').map_or((None, server), |(user, host)| (Some(user), host));
        (user, host, path)
    } else {
        let (user, rest) = address.split_once('@').ok_or(OTHER)?;
        // The address of a computer can have a `:` in it, and stands in brackets then.
        let end = if rest.starts_with('[') { rest.find("]:").map(|end| end + 1) } else { rest.find(':') };
        let (host, path) = rest.split_at(end.ok_or(OTHER)?);
        let path = &path[1..];
        if path.is_empty() || user.contains(['/', '\\', ' ']) {
            return Err(OTHER);
        }
        if user.contains(':') {
            return Err(PASSWORD);
        }
        (Some(user), host, path)
    };
    // SSH would take a name with `-` for an option.
    if is_bad(host) || user.is_some_and(is_bad) {
        return Err(OTHER);
    }
    let path = path.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    let path = path.strip_suffix("/.git").unwrap_or(path).trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    Ok((address, if crate::project_name(name).is_ok() { name } else { "" }))
}
