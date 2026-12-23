//! Splits a shell command line into simple commands of words.
//!
//! Code that needs to know which programs a command runs reads it through
//! here: the git metadata check (`git_write_command`) and the irreversible
//! command check (`irreversible_command`). It follows quoting, escapes, and
//! separators, not the whole shell grammar.
//!
//! [`simple_commands`] is strict: it refuses every shape it does not follow
//! (substitution, a heredoc, an unterminated quote). [`parse`] reads any
//! input: it marks words whose value is only known when the shell runs, keeps
//! the bodies of command substitutions so they can be read as commands of
//! their own, keeps heredoc bodies and here-strings as the input of their
//! command, and skips comments.

/// The shell a command is written for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShellDialect {
    /// sh, bash, zsh, and Git Bash on Windows.
    Posix,
    PowerShell,
    Cmd,
}

impl ShellDialect {
    pub(crate) fn from_kind(kind: orca_platform::shell::ShellKind) -> Self {
        use orca_platform::shell::ShellKind;
        match kind {
            ShellKind::Posix | ShellKind::GitBash => Self::Posix,
            ShellKind::PowerShell(_) => Self::PowerShell,
            ShellKind::Cmd => Self::Cmd,
        }
    }
}

/// One word of a simple command, with its quotes removed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ShellWord {
    pub(crate) text: String,
    /// Holds a variable, a command substitution, or another expansion whose
    /// value is only known when the shell runs.
    pub(crate) expands: bool,
    /// Holds an unquoted wildcard (`*`, `?`, `[`).
    pub(crate) glob: bool,
    /// Holds an unquoted brace list (`{a,b}`) or sequence (`{1..3}`), which
    /// the shell expands into several words.
    pub(crate) brace: bool,
    /// Starts with an unquoted `~`.
    pub(crate) tilde: bool,
}

/// A command line split into simple commands.
#[derive(Debug, Default)]
pub(crate) struct ShellScript {
    pub(crate) commands: Vec<Vec<ShellWord>>,
    /// The bodies of command substitutions (`$(…)`, backticks, and process
    /// substitution), which run as commands of their own.
    pub(crate) substitutions: Vec<String>,
    /// What a command reads on its input from a heredoc or a here-string,
    /// by the command's index.
    pub(crate) heredocs: Vec<(usize, String)>,
}

/// Splits `command` into simple commands of unquoted words. `Err` marks a
/// shape this parser does not follow.
pub(crate) fn simple_commands(command: &str) -> Result<Vec<Vec<String>>, ()> {
    let script = Scanner::new(command, false).posix()?;
    Ok(script
        .commands
        .into_iter()
        .map(|words| words.into_iter().map(|word| word.text).collect())
        .collect())
}

/// Splits `command`, written for `dialect`, into simple commands. Never fails:
/// an unterminated quote or substitution runs to the end of the input.
pub(crate) fn parse(command: &str, dialect: ShellDialect) -> ShellScript {
    let scanner = Scanner::new(command, true);
    let script = match dialect {
        ShellDialect::Posix => scanner.posix(),
        ShellDialect::PowerShell => Ok(scanner.powershell()),
        ShellDialect::Cmd => Ok(scanner.cmd()),
    };
    script.unwrap_or_default()
}

/// Drops redirections (`> file`, `2>&1`, `<in`), which are not arguments.
pub(crate) fn strip_redirections(words: &[String]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut skip_target = false;
    for word in words {
        if std::mem::take(&mut skip_target) {
            continue;
        }
        match redirection(word) {
            Some(needs_target) => skip_target = needs_target,
            None => kept.push(word.clone()),
        }
    }
    kept
}

/// [`strip_redirections`] for words that carry their expansion marks.
pub(crate) fn strip_word_redirections(words: &[ShellWord]) -> Vec<ShellWord> {
    let mut kept = Vec::new();
    let mut skip_target = false;
    for word in words {
        if std::mem::take(&mut skip_target) {
            continue;
        }
        // PowerShell's `*>` redirects every stream.
        match redirection(word.text.strip_prefix('*').unwrap_or(&word.text)) {
            Some(needs_target) => skip_target = needs_target,
            None => kept.push(word.clone()),
        }
    }
    kept
}

/// `Some(true)` for a redirection whose target is the next word.
fn redirection(word: &str) -> Option<bool> {
    let rest = word.trim_start_matches(|character: char| character.is_ascii_digit());
    let rest = rest.strip_prefix('&').unwrap_or(rest);
    [">>", ">|", ">&", "<&", "<>", ">", "<"]
        .iter()
        .find_map(|operator| rest.strip_prefix(*operator))
        .map(str::is_empty)
}

/// The variable a `NAME=value` word assigns.
pub(crate) fn assignment_name(word: &str) -> Option<&str> {
    let (name, _) = word.split_once('=')?;
    let mut characters = name.chars();
    let first = characters.next()?;
    ((first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric()))
    .then_some(name)
}

struct Scanner<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    lenient: bool,
    script: ShellScript,
    words: Vec<ShellWord>,
    word: ShellWord,
    in_word: bool,
    /// The heredocs opened on the current line, read after it ends.
    heredocs: Vec<PendingHeredoc>,
    /// The next word is a here-string: the input of the current command.
    here_string: bool,
}

/// A heredoc whose body follows the line that opened it.
struct PendingHeredoc {
    /// The index of the command that reads it; `None` when no command does.
    command: Option<usize>,
    delimiter: String,
    /// `<<-` strips leading tabs.
    strip_tabs: bool,
    /// A quoted delimiter keeps the body as text; otherwise the shell
    /// expands it, running its command substitutions.
    quoted: bool,
}

impl<'a> Scanner<'a> {
    fn new(command: &'a str, lenient: bool) -> Self {
        Self {
            chars: command.chars().peekable(),
            lenient,
            script: ShellScript::default(),
            words: Vec::new(),
            word: ShellWord::default(),
            in_word: false,
            heredocs: Vec::new(),
            here_string: false,
        }
    }

    fn push(&mut self, character: char) {
        self.word.text.push(character);
        self.in_word = true;
    }

    fn end_word(&mut self) {
        if self.in_word {
            let word = std::mem::take(&mut self.word);
            if std::mem::take(&mut self.here_string) {
                let command = self.script.commands.len();
                self.script.heredocs.push((command, word.text));
            } else {
                self.words.push(word);
            }
            self.in_word = false;
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.here_string = false;
        let index = self.script.commands.len();
        if self.words.is_empty() {
            // Nothing reads a heredoc opened without a command.
            for heredoc in &mut self.heredocs {
                if heredoc.command == Some(index) {
                    heredoc.command = None;
                }
            }
            self.script
                .heredocs
                .retain(|(command, _)| *command != index);
        } else {
            self.script.commands.push(std::mem::take(&mut self.words));
        }
    }

    fn finish(mut self) -> ShellScript {
        self.end_command();
        self.script
    }

    /// Marks an unquoted wildcard or a leading `~` in lenient mode.
    fn mark_unquoted(&mut self, character: char, wildcards: &[char]) {
        if !self.lenient {
            return;
        }
        if character == '~' && !self.in_word {
            self.word.tilde = true;
        }
        if wildcards.contains(&character) {
            self.word.glob = true;
        }
    }

    /// Reads up to the `)` matching an already consumed `(`, skipping quoted
    /// text, and returns what lies between.
    fn parenthesized(&mut self) -> String {
        let mut body = String::new();
        let mut depth = 1;
        while let Some(character) = self.chars.next() {
            match character {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                '\'' | '"' => {
                    body.push(character);
                    for quoted in self.chars.by_ref() {
                        body.push(quoted);
                        if quoted == character {
                            break;
                        }
                    }
                    continue;
                }
                '\\' => {
                    body.push(character);
                    if let Some(escaped) = self.chars.next() {
                        body.push(escaped);
                    }
                    continue;
                }
                _ => {}
            }
            body.push(character);
        }
        body
    }

    /// Reads up to an unescaped backtick.
    fn backticked(&mut self) -> String {
        let mut body = String::new();
        while let Some(character) = self.chars.next() {
            match character {
                '`' => break,
                '\\' => {
                    if let Some(escaped) = self.chars.next() {
                        body.push(escaped);
                    }
                }
                other => body.push(other),
            }
        }
        body
    }

    /// Reads a backtick substitution after its opening backtick was consumed.
    fn backtick_substitution(&mut self) {
        let body = self.backticked();
        self.word.text.push_str(&format!("`{body}`"));
        self.script.substitutions.push(body);
        self.word.expands = true;
        self.in_word = true;
    }

    /// Notes a `$` expansion after its `$` was consumed; strict mode keeps the
    /// `$` as text.
    fn posix_dollar(&mut self) -> Result<(), ()> {
        if self.chars.peek() == Some(&'(') {
            if !self.lenient {
                return Err(());
            }
            self.chars.next();
            let body = self.parenthesized();
            self.word.text.push_str(&format!("$({body})"));
            // `$((…))` is arithmetic, not a command.
            if !body.starts_with('(') {
                self.script.substitutions.push(body);
            }
            self.word.expands = true;
            self.in_word = true;
            return Ok(());
        }
        if self.lenient
            && self.chars.peek().is_some_and(|next| {
                next.is_ascii_alphanumeric()
                    || matches!(next, '_' | '{' | '?' | '#' | '@' | '*' | '!' | '$' | '-')
            })
        {
            self.word.expands = true;
        }
        self.push('$');
        Ok(())
    }

    /// Consumes a heredoc's delimiter after `<<` and notes the heredoc for
    /// the current command.
    fn open_heredoc(&mut self) {
        let strip_tabs = self.chars.next_if_eq(&'-').is_some();
        while self
            .chars
            .next_if(|next| *next == ' ' || *next == '\t')
            .is_some()
        {}
        let mut delimiter = String::new();
        let mut quoted = false;
        while let Some(&next) = self.chars.peek() {
            if next.is_whitespace() || matches!(next, ';' | '|' | '&' | '<' | '>' | '(' | ')') {
                break;
            }
            self.chars.next();
            if matches!(next, '\'' | '"' | '\\') {
                quoted = true;
            } else {
                delimiter.push(next);
            }
        }
        self.heredocs.push(PendingHeredoc {
            command: Some(self.script.commands.len()),
            delimiter,
            strip_tabs,
            quoted,
        });
    }

    /// Reads the bodies of the heredocs opened on the line that just ended:
    /// each becomes the input of its command, and an unquoted one's command
    /// substitutions run as commands of their own.
    fn read_heredocs(&mut self) {
        for heredoc in std::mem::take(&mut self.heredocs) {
            let mut body = Vec::new();
            loop {
                let mut line = String::new();
                let mut ended = false;
                for character in self.chars.by_ref() {
                    if character == '\n' {
                        ended = true;
                        break;
                    }
                    line.push(character);
                }
                let line = if heredoc.strip_tabs {
                    line.trim_start_matches('\t').to_string()
                } else {
                    line
                };
                if line == heredoc.delimiter {
                    break;
                }
                body.push(line);
                if !ended {
                    break;
                }
            }
            let body = body.join("\n");
            if !heredoc.quoted {
                self.script
                    .substitutions
                    .extend(heredoc_substitutions(&body));
            }
            if let Some(command) = heredoc.command {
                self.script.heredocs.push((command, body));
            }
        }
    }

    fn posix(mut self) -> Result<ShellScript, ()> {
        while let Some(character) = self.chars.next() {
            match character {
                '\\' => match self.chars.next() {
                    Some('\n') => {}
                    Some(escaped) => self.push(escaped),
                    None if self.lenient => {}
                    None => return Err(()),
                },
                '\'' => {
                    self.in_word = true;
                    loop {
                        match self.chars.next() {
                            Some('\'') => break,
                            Some(quoted) => self.word.text.push(quoted),
                            None if self.lenient => break,
                            None => return Err(()),
                        }
                    }
                }
                '"' => {
                    self.in_word = true;
                    loop {
                        match self.chars.next() {
                            Some('"') => break,
                            Some('`') if self.lenient => self.backtick_substitution(),
                            Some('`') => return Err(()),
                            Some('$') => self.posix_dollar()?,
                            Some('\\') => match self.chars.next() {
                                Some(escaped) => self.word.text.push(escaped),
                                None if self.lenient => break,
                                None => return Err(()),
                            },
                            Some(quoted) => self.word.text.push(quoted),
                            None if self.lenient => break,
                            None => return Err(()),
                        }
                    }
                }
                '`' if self.lenient => self.backtick_substitution(),
                '`' => return Err(()),
                // `$'…'` decodes escapes; `$"…"` is a double-quoted string.
                '$' if self.lenient && self.chars.next_if_eq(&'\'').is_some() => {
                    self.ansi_c_quoted()
                }
                '$' if self.lenient && self.chars.peek() == Some(&'"') => {}
                '$' => self.posix_dollar()?,
                '<' if self.chars.peek() == Some(&'<') => {
                    if !self.lenient {
                        return Err(());
                    }
                    self.chars.next();
                    self.end_word();
                    if self.chars.next_if_eq(&'<').is_some() {
                        // A here-string: its word is input, not an argument.
                        self.here_string = true;
                    } else {
                        self.open_heredoc();
                    }
                }
                '<' | '>' if self.lenient && self.chars.peek() == Some(&'(') => {
                    self.chars.next();
                    let body = self.parenthesized();
                    self.word.text.push_str(&format!("{character}({body})"));
                    self.script.substitutions.push(body);
                    self.word.expands = true;
                    self.in_word = true;
                }
                // `2>&1` and `<&0` duplicate a descriptor; the `&` is not a separator.
                '&' if self.word.text.ends_with('>') || self.word.text.ends_with('<') => {
                    self.push('&')
                }
                '#' if self.lenient && !self.in_word => {
                    while self.chars.next_if(|next| *next != '\n').is_some() {}
                }
                ';' | '\n' | '(' | ')' | '|' | '&' => {
                    if matches!(character, '|' | '&')
                        && matches!(self.chars.peek(), Some('|' | '&'))
                    {
                        self.chars.next();
                    }
                    self.end_command();
                    if character == '\n' && !self.heredocs.is_empty() {
                        self.read_heredocs();
                    }
                }
                space if space.is_whitespace() => self.end_word(),
                '{' if self.lenient && self.brace_list_ahead() => {
                    self.word.brace = true;
                    self.push('{');
                }
                other => {
                    self.mark_unquoted(other, &['*', '?', '[']);
                    self.push(other);
                }
            }
        }
        Ok(self.finish())
    }

    /// Whether the unquoted `{` just consumed opens a brace list (`{a,b}`)
    /// or sequence (`{1..3}`) that ends in this word.
    fn brace_list_ahead(&self) -> bool {
        let mut ahead = self.chars.clone();
        let mut depth = 1;
        let mut comma = false;
        let mut body = String::new();
        while let Some(character) = ahead.next() {
            match character {
                '\\' => {
                    ahead.next();
                    body.push('\\');
                }
                '\'' | '"' => {
                    for quoted in ahead.by_ref() {
                        if quoted == character {
                            break;
                        }
                    }
                    body.push('\'');
                }
                '{' => {
                    depth += 1;
                    body.push('{');
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return comma || is_brace_sequence(&body);
                    }
                    body.push('}');
                }
                ',' if depth == 1 => comma = true,
                end if end.is_whitespace()
                    || matches!(end, ';' | '|' | '&' | '(' | ')' | '<' | '>') =>
                {
                    return false;
                }
                other => body.push(other),
            }
        }
        false
    }

    /// Reads a `$'…'` string after its opening quote was consumed, decoding
    /// its escapes the way bash does. A byte that is not ASCII leaves the
    /// word's value unknown.
    fn ansi_c_quoted(&mut self) {
        self.in_word = true;
        while let Some(character) = self.chars.next() {
            if character == '\'' {
                break;
            }
            if character != '\\' {
                self.word.text.push(character);
                continue;
            }
            let Some(escaped) = self.chars.next() else {
                break;
            };
            let decoded = match escaped {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'a' => '\u{7}',
                'b' => '\u{8}',
                'e' | 'E' => '\u{1b}',
                'f' => '\u{c}',
                'v' => '\u{b}',
                '\\' | '\'' | '"' | '?' => escaped,
                'c' => match self.chars.next() {
                    Some(control) => char::from(control as u8 & 0x1f),
                    None => break,
                },
                'x' | 'u' | 'U' | '0'..='7' => {
                    let (radix, most) = match escaped {
                        'x' => (16, 2),
                        'u' => (16, 4),
                        'U' => (16, 8),
                        _ => (8, 2),
                    };
                    let mut digits = String::new();
                    if escaped.is_digit(8) {
                        digits.push(escaped);
                    }
                    while digits.len() < most + usize::from(escaped.is_digit(8))
                        && let Some(digit) = self.chars.next_if(|next| next.is_digit(radix))
                    {
                        digits.push(digit);
                    }
                    let value = u32::from_str_radix(&digits, radix).ok();
                    match value.and_then(char::from_u32) {
                        // `\x` and octal escapes write bytes, not characters,
                        // and bash ends the word at a NUL.
                        Some(decoded)
                            if decoded != '\0'
                                && (decoded.is_ascii() || matches!(escaped, 'u' | 'U')) =>
                        {
                            decoded
                        }
                        _ if digits.is_empty() => {
                            self.word.text.push('\\');
                            escaped
                        }
                        _ => {
                            self.word.expands = true;
                            continue;
                        }
                    }
                }
                other => {
                    self.word.text.push('\\');
                    other
                }
            };
            self.word.text.push(decoded);
        }
    }

    /// Notes a PowerShell `$` expansion after its `$` was consumed.
    fn powershell_dollar(&mut self) {
        self.word.expands = true;
        self.push('$');
        if self.chars.next_if_eq(&'(').is_some() {
            let body = self.parenthesized();
            self.word.text.push_str(&format!("({body})"));
            self.script.substitutions.push(body);
        }
    }

    fn powershell(mut self) -> ShellScript {
        while let Some(character) = self.chars.next() {
            match character {
                '`' => match self.chars.next() {
                    Some('\n') | None => {}
                    Some(escaped) => self.push(escaped),
                },
                '\'' => {
                    self.in_word = true;
                    while let Some(quoted) = self.chars.next() {
                        // `''` is a quote inside a quoted string.
                        if quoted == '\'' && self.chars.next_if_eq(&'\'').is_none() {
                            break;
                        }
                        self.word.text.push(quoted);
                    }
                }
                '"' => {
                    self.in_word = true;
                    while let Some(quoted) = self.chars.next() {
                        match quoted {
                            '"' if self.chars.next_if_eq(&'"').is_none() => break,
                            '`' => {
                                if let Some(escaped) = self.chars.next() {
                                    self.word.text.push(escaped);
                                }
                            }
                            '$' => self.powershell_dollar(),
                            other => self.word.text.push(other),
                        }
                    }
                }
                '$' => self.powershell_dollar(),
                '@' if self.chars.peek() == Some(&'(') => {
                    self.chars.next();
                    let body = self.parenthesized();
                    self.word.text.push_str(&format!("@({body})"));
                    self.script.substitutions.push(body);
                    self.word.expands = true;
                    self.in_word = true;
                }
                '<' if self.chars.peek() == Some(&'#') => {
                    let mut previous = '\0';
                    for comment in self.chars.by_ref() {
                        if previous == '#' && comment == '>' {
                            break;
                        }
                        previous = comment;
                    }
                }
                '#' if !self.in_word => while self.chars.next_if(|next| *next != '\n').is_some() {},
                '&' if self.word.text.ends_with('>') => self.push('&'),
                ';' | '\n' | '(' | ')' | '{' | '}' | '|' | '&' => {
                    if matches!(character, '|' | '&')
                        && matches!(self.chars.peek(), Some('|' | '&'))
                    {
                        self.chars.next();
                    }
                    self.end_command();
                }
                ',' => self.end_word(),
                space if space.is_whitespace() => self.end_word(),
                other => {
                    self.mark_unquoted(other, &['*', '?', '[']);
                    self.push(other);
                }
            }
        }
        self.finish()
    }

    fn cmd(mut self) -> ShellScript {
        while let Some(character) = self.chars.next() {
            match character {
                '^' => match self.chars.next() {
                    Some('\n') | None => {}
                    Some(escaped) => self.push(escaped),
                },
                '"' => {
                    self.in_word = true;
                    for quoted in self.chars.by_ref() {
                        match quoted {
                            '"' => break,
                            '%' => {
                                self.word.expands = true;
                                self.word.text.push('%');
                            }
                            other => self.word.text.push(other),
                        }
                    }
                }
                '%' => {
                    self.word.expands = true;
                    self.push('%');
                }
                '&' if self.word.text.ends_with('>') || self.word.text.ends_with('<') => {
                    self.push('&')
                }
                '\r' | ';' | '\n' | '(' | ')' | '|' | '&' => {
                    if matches!(character, '|' | '&')
                        && matches!(self.chars.peek(), Some('|' | '&'))
                    {
                        self.chars.next();
                    }
                    if character == ';' {
                        // `;` separates arguments in cmd, not commands.
                        self.end_word();
                    } else {
                        self.end_command();
                    }
                }
                space if space.is_whitespace() || space == ',' => self.end_word(),
                other => {
                    self.mark_unquoted(other, &['*', '?']);
                    self.push(other);
                }
            }
        }
        self.finish()
    }
}

/// The command substitutions in an unquoted heredoc body, which the shell
/// runs as it reads the heredoc.
fn heredoc_substitutions(body: &str) -> Vec<String> {
    let mut scanner = Scanner::new(body, true);
    while let Some(character) = scanner.chars.next() {
        match character {
            '\\' => {
                scanner.chars.next();
            }
            '`' => scanner.backtick_substitution(),
            '$' => {
                // Lenient mode never fails.
                let _ = scanner.posix_dollar();
            }
            _ => {}
        }
    }
    scanner.script.substitutions
}

/// Whether the inside of a `{…}` without commas is a sequence bash
/// expands: `1..3`, `a..z`, `1..9..2`.
fn is_brace_sequence(body: &str) -> bool {
    let parts = body.split("..").collect::<Vec<_>>();
    matches!(parts.len(), 2 | 3)
        && parts.iter().all(|part| {
            let digits = part.strip_prefix('-').unwrap_or(part);
            !digits.is_empty()
                && digits
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
}

#[cfg(test)]
mod tests {
    use super::{ShellDialect, ShellWord, parse, simple_commands};

    fn words(command: &str, dialect: ShellDialect) -> Vec<Vec<String>> {
        parse(command, dialect)
            .commands
            .into_iter()
            .map(|words| words.into_iter().map(|word| word.text).collect())
            .collect()
    }

    #[test]
    fn the_strict_split_refuses_what_it_does_not_follow() {
        for command in [
            "git commit -m \"$(date)\"",
            "git commit -m `date`",
            "cat <<EOF\nx\nEOF",
            "echo 'unterminated",
            "echo trailing\\",
        ] {
            assert_eq!(simple_commands(command), Err(()), "{command}");
        }
        assert_eq!(
            simple_commands("git add -A && git commit -m 'x; y' 2>&1 | tee log"),
            Ok(vec![
                vec!["git".into(), "add".into(), "-A".into()],
                vec![
                    "git".into(),
                    "commit".into(),
                    "-m".into(),
                    "x; y".into(),
                    "2>&1".into()
                ],
                vec!["tee".into(), "log".into()],
            ])
        );
        // A strict split keeps `$` and `#` as text.
        assert_eq!(
            simple_commands("echo $HOME # note"),
            Ok(vec![vec![
                "echo".into(),
                "$HOME".into(),
                "#".into(),
                "note".into()
            ]])
        );
    }

    #[test]
    fn a_lenient_posix_split_marks_expansions_and_keeps_substitutions() {
        let script = parse(
            "rm -rf \"$DIR\" ~/x *.log $(cat list) `pwd` 'a b'",
            ShellDialect::Posix,
        );
        let [words] = script.commands.as_slice() else {
            panic!("{:?}", script.commands);
        };
        let marks: Vec<_> = words
            .iter()
            .map(|word| (word.text.as_str(), word.expands, word.glob, word.tilde))
            .collect();
        assert_eq!(
            marks,
            [
                ("rm", false, false, false),
                ("-rf", false, false, false),
                ("$DIR", true, false, false),
                ("~/x", false, false, true),
                ("*.log", false, true, false),
                ("$(cat list)", true, false, false),
                ("`pwd`", true, false, false),
                ("a b", false, false, false),
            ]
        );
        assert_eq!(script.substitutions, ["cat list", "pwd"]);
    }

    #[test]
    fn a_lenient_posix_split_marks_brace_lists_and_decodes_ansi_c_quotes() {
        let script = parse(
            "rm {a,b} x{1..3} {a..z} a{,b} x{} y{z} 'a{b,c}' {a \\{a,b} $'\\x2fsrv\\tx\\'' $\"src\" \"$'a'\"",
            ShellDialect::Posix,
        );
        let [words] = script.commands.as_slice() else {
            panic!("{:?}", script.commands);
        };
        let marks: Vec<_> = words
            .iter()
            .map(|word| (word.text.as_str(), word.brace, word.expands))
            .collect();
        assert_eq!(
            marks,
            [
                ("rm", false, false),
                ("{a,b}", true, false),
                ("x{1..3}", true, false),
                ("{a..z}", true, false),
                ("a{,b}", true, false),
                ("x{}", false, false),
                ("y{z}", false, false),
                ("a{b,c}", false, false),
                ("{a", false, false),
                ("{a,b}", false, false),
                ("/srv\tx'", false, false),
                ("src", false, false),
                ("$'a'", false, false),
            ]
        );
    }

    #[test]
    fn heredoc_bodies_and_comments_are_not_commands() {
        assert_eq!(
            words(
                "cat > run.sh <<'EOF'\nrm -rf \"$TMP\"\nEOF\necho done # rm -rf /",
                ShellDialect::Posix
            ),
            [vec!["cat", ">", "run.sh"], vec!["echo", "done"],]
        );
        assert_eq!(
            words(
                "cat <<-END\n\tgit push --force\n\tEND\nls",
                ShellDialect::Posix
            ),
            [vec!["cat"], vec!["ls"]]
        );
    }

    #[test]
    fn heredoc_bodies_and_here_strings_are_kept_as_the_input_of_their_command() {
        let script = parse(
            "cat <<'EOF' | bash\nrm -rf /x\nEOF\nsh <<-END\n\tgit push\n\tEND\nbash <<< 'ls -l' && echo $(<<EOF cat\n$(date)\nEOF\n)",
            ShellDialect::Posix,
        );
        assert_eq!(
            script
                .commands
                .iter()
                .map(|words| words
                    .iter()
                    .map(|word| word.text.as_str())
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            [
                vec!["cat"],
                vec!["bash"],
                vec!["sh"],
                vec!["bash"],
                vec!["echo", "$(<<EOF cat\n$(date)\nEOF\n)"],
            ]
        );
        assert_eq!(
            script.heredocs,
            [
                (0, "rm -rf /x".to_string()),
                (2, "git push".to_string()),
                (3, "ls -l".to_string()),
            ]
        );
        // An unquoted heredoc runs its substitutions while it is read; a
        // quoted one keeps them as text.
        let script = parse(
            "cat <<EOF\n`whoami` $(git push --force) $((1 + 2))\nEOF\ncat <<'EOF'\n$(rm -rf /)\nEOF",
            ShellDialect::Posix,
        );
        assert_eq!(script.substitutions, ["whoami", "git push --force"]);
    }

    #[test]
    fn an_unterminated_quote_still_leaves_the_earlier_lines() {
        assert_eq!(
            words("rm -rf /tmp/x\necho \"oops", ShellDialect::Posix),
            [vec!["rm", "-rf", "/tmp/x"], vec!["echo", "oops"]]
        );
    }

    #[test]
    fn powershell_and_cmd_follow_their_own_quoting() {
        assert_eq!(
            words(
                "Remove-Item -Recurse 'C:\\a b',\"x\" ; Get-ChildItem | ForEach-Object { Remove-Item $_ }",
                ShellDialect::PowerShell
            ),
            [
                vec!["Remove-Item", "-Recurse", "C:\\a b", "x"],
                vec!["Get-ChildItem"],
                vec!["ForEach-Object"],
                vec!["Remove-Item", "$_"],
            ]
        );
        let script = parse("rd /s /q \"%TEMP%\\x\" & del a^&b", ShellDialect::Cmd);
        assert_eq!(
            script.commands,
            [
                vec![
                    ShellWord {
                        text: "rd".into(),
                        ..ShellWord::default()
                    },
                    ShellWord {
                        text: "/s".into(),
                        ..ShellWord::default()
                    },
                    ShellWord {
                        text: "/q".into(),
                        ..ShellWord::default()
                    },
                    ShellWord {
                        text: "%TEMP%\\x".into(),
                        expands: true,
                        ..ShellWord::default()
                    },
                ],
                vec![
                    ShellWord {
                        text: "del".into(),
                        ..ShellWord::default()
                    },
                    ShellWord {
                        text: "a&b".into(),
                        ..ShellWord::default()
                    },
                ],
            ]
        );
    }
}
