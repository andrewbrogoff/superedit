//! Splits what the user types as the arguments of a program, such as `--name "two words" -v`, as a shell would.
//!
//! Only quotes and backslashes mean something. Variables, `~`, `*` and `;` stand for themselves, so nothing here can run or look for
//! anything. If a path is typed on Windows, its backslashes must stay, so `has_escapes` is false there.

/// Gives the arguments, or the quote that has no other one to close it.
pub fn split_arguments(text: &str, has_escapes: bool) -> Result<Vec<String>, char> {
    let mut arguments = Vec::new();
    // `None` between two arguments. An empty one, such as `""`, is there too.
    let mut argument: Option<String> = None;
    let mut open = None;
    let mut signs = text.chars().peekable();
    while let Some(sign) = signs.next() {
        match (open, sign) {
            (None, ' ' | '\t' | '\n') => arguments.extend(argument.take()),
            (None, '"' | '\'') => {
                open = Some(sign);
                argument.get_or_insert_default();
            }
            (Some(quote), _) if sign == quote => open = None,
            (None | Some('"'), '\\') if has_escapes => {
                // Between double quotes, a backslash only counts before the signs that would mean something there.
                let next = signs.next_if(|next| open.is_none() || matches!(next, '"' | '\\' | '$' | '`'));
                argument.get_or_insert_default().push(next.unwrap_or(sign));
            }
            _ => argument.get_or_insert_default().push(sign),
        }
    }
    arguments.extend(argument);
    open.map_or(Ok(arguments), Err)
}
