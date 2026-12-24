//! The extra JVM arguments a player typed.

pub(crate) fn custom_jvm_arguments(text: &str) -> Result<Vec<String>, String> {
    let mut chars = text.chars().peekable();
    let mut args = Vec::new();
    let mut quote = None;
    let mut current = String::new();
    let mut started = false;
    while let Some(ch) = chars.next() {
        if ch.is_whitespace() && quote.is_none() {
            if started {
                args.push(std::mem::take(&mut current));
                started = false;
            }
            continue;
        }
        started = true;
        // Backslashes are literal unless a double quote follows: then each
        // pair is one backslash, and an odd one left over escapes the quote.
        if ch == '\\' {
            let mut run = 1;
            while chars.next_if_eq(&'\\').is_some() {
                run += 1;
            }
            let before_quote = chars.peek() == Some(&'"');
            current.extend(std::iter::repeat_n('\\', if before_quote { run / 2 } else { run }));
            if before_quote && run % 2 == 1 {
                chars.next();
                current.push('"');
            }
            continue;
        }
        // Single quotes group values, path components and path-list entries.
        // An apostrophe inside a word such as O'Brien remains literal.
        let group_start = current.is_empty() || current.ends_with(['=', ':', '\\', '/', ';']);
        match ch {
            '"' | '\'' if quote == Some(ch) => quote = None,
            '"' if quote.is_none() => quote = Some(ch),
            '\'' if quote.is_none() && group_start => quote = Some(ch),
            _ => current.push(ch),
        }
    }
    if quote.is_some() {
        return Err("JVM 参数引号不匹配".into());
    }
    if started {
        args.push(current);
    }
    for argument in &args {
        let name = argument.split_once('=').map_or(argument.as_str(), |(name, _)| name);
        if !name.starts_with('-')
            || matches!(name, "-jar" | "-cp" | "-classpath" | "--class-path" | "--module-path" | "-p" | "--module" | "-m")
        {
            return Err("自定义 JVM 参数不能覆盖主类、classpath 或响应文件".into());
        }
    }
    Ok(args)
}
