//! cURL command lines to Hurl requests: reads them as a shell does (quotes, `$'…'`, `\` at a
//! line's end, `$TOKEN` as a variable), as Windows' prompt does (`^"`) and as PowerShell does
//! (a backtick at a line's end, `$env:TOKEN`), with the options that browsers, API docs and other tools write.

/// One word of a command.
struct Word {
    text: String,
    /// Written without quotes, so `|` or `>` in it was an operator.
    bare: bool,
}

struct Command {
    /// 1-based line it starts on.
    line: usize,
    words: Vec<Word>,
    /// The first command on its line, not one after `&&`, `;` or `|`.
    leads: bool,
}

/// Converts the cURL commands in `text` to Hurl. Comments and `$ ` prompts are skipped.
pub fn to_hurl(text: &str) -> Result<String, String> {
    let text = text.replace("\r\n", "\n");
    let text = if is_windows_prompt(&text) {
        from_windows_prompt(&text)
    } else if is_powershell(&text) {
        from_powershell(&text)
    } else {
        text
    };
    let mut requests = Vec::new();
    for command in split(&text)? {
        let mut words = command.words.iter().map(|w| w.text.as_str());
        let name = words.next().unwrap_or_default();
        if !matches!(name, "curl" | "curl.exe") {
            if !command.leads {
                continue; // `| jq .`, `&& echo done`
            }
            let head: String = text
                .lines()
                .nth(command.line - 1)
                .unwrap_or(name)
                .trim()
                .chars()
                .take(40)
                .collect();
            return Err(format!("Line {}: not a cURL command: {head}", command.line));
        }
        let at = |e: String| {
            format!(
                "Can not convert the cURL command at line {}: {e}",
                command.line
            )
        };
        let words: Vec<&str> = words.collect();
        for part in words.split(|w| matches!(*w, "--next" | "-:")) {
            requests.extend(Curl::read(part).and_then(|c| c.write()).map_err(at)?);
        }
    }
    if requests.is_empty() {
        return Err("No cURL command to import.".to_string());
    }
    Ok(requests.join("\n"))
}

/// Whether `text` is what a browser copies for Windows' command prompt.
fn is_windows_prompt(text: &str) -> bool {
    text.contains("^\"") || text.lines().any(|l| l.ends_with(" ^"))
}

/// Text for Windows' prompt as a shell would have it: `^` escapes a character, a line that
/// ends with it goes on, and an empty line after that is a line break in the text.
fn from_windows_prompt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '^' => match chars.next() {
                Some('\n') if chars.next_if_eq(&'\n').is_some() => out.push('\n'),
                Some('\n') => out.push(' '),
                Some(next) => out.push(next),
                None => {}
            },
            // A shell's variables and commands mean nothing here.
            '$' | '`' => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out
}

/// PowerShell ends a continued line with a backtick, and names the environment `$env:`.
fn is_powershell(text: &str) -> bool {
    text.contains("$env:") || text.lines().any(|l| l.ends_with(" `"))
}

/// PowerShell text as a shell would have it: a backtick escapes the next character.
fn from_powershell(text: &str) -> String {
    text.replace('`', "\\").replace("$env:", "$")
}

/// Splits shell text into commands.
fn split(text: &str) -> Result<Vec<Command>, String> {
    let mut commands: Vec<Command> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let (mut line, mut start, mut leads) = (1, 1, true);
    // The word after `>` is a file curl's output goes to.
    let mut redirect = false;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    macro_rules! end_word {
        () => {
            if let Some(w) = word.take() {
                if !std::mem::take(&mut redirect) {
                    if !(words.is_empty() && w.bare && matches!(w.text.as_str(), "$" | "%" | ">")) {
                        if words.is_empty() {
                            start = line;
                        }
                        words.push(w);
                    }
                }
            }
        };
    }
    macro_rules! end_command {
        ($next_leads:expr) => {
            end_word!();
            if !words.is_empty() {
                commands.push(Command {
                    line: start,
                    words: std::mem::take(&mut words),
                    leads,
                });
            }
            redirect = false;
            leads = $next_leads;
        };
    }
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        i += 1;
        match c {
            '\n' => {
                end_command!(true);
                line += 1;
            }
            ' ' | '\t' => {
                end_word!();
            }
            '#' if word.is_none() => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            ';' | '|' => {
                end_command!(false);
            }
            // `&` between words; one in an address that was pasted without quotes is text.
            '&' if next.is_none_or(|n| n == '&' || n.is_whitespace()) => {
                end_command!(false);
                if next == Some('&') {
                    i += 1;
                }
            }
            '>' if !words.is_empty() => {
                // `2>` names the stream.
                if word
                    .as_ref()
                    .is_some_and(|w| w.bare && w.text.chars().all(|c| c.is_ascii_digit()))
                {
                    word = None;
                }
                end_word!();
                while matches!(chars.get(i), Some('>' | '&')) {
                    i += 1;
                }
                redirect = true;
            }
            '\\' => match next {
                Some('\n') => {
                    line += 1;
                    i += 1;
                }
                Some(n) => {
                    push(&mut word, n, false);
                    i += 1;
                }
                None => {}
            },
            '\'' | '"' => {
                let w = open(&mut word);
                let from = line;
                let ansi = c == '\'' && w.text.ends_with('$') && !w.text.ends_with("\\$");
                if ansi {
                    w.text.pop();
                }
                loop {
                    let Some(&q) = chars.get(i) else {
                        return Err(format!("Line {from}: a {c} quote is not closed."));
                    };
                    i += 1;
                    if q == '\n' {
                        line += 1;
                    }
                    if q == c {
                        break;
                    }
                    let n = chars.get(i).copied();
                    if ansi && q == '\\' {
                        i = ansi_escape(&chars, i, &mut w.text);
                    } else if c == '"'
                        && q == '\\'
                        && matches!(n, Some('"' | '\\' | '$' | '`' | '\n'))
                    {
                        i += 1;
                        if n == Some('\n') {
                            line += 1;
                        } else {
                            w.text.extend(n);
                        }
                    } else if c == '"' && q == '$' {
                        i = variable(&chars, i, &mut w.text);
                    } else {
                        w.text.push(q);
                    }
                }
            }
            '$' if next != Some('\'') => {
                let mut text = String::new();
                i = variable(&chars, i, &mut text);
                let w = word.get_or_insert(Word {
                    text: String::new(),
                    bare: true,
                });
                w.text.push_str(&text);
            }
            _ => push(&mut word, c, true),
        }
    }
    end_command!(true);
    let _ = (redirect, leads);
    Ok(commands)
}

fn open(word: &mut Option<Word>) -> &mut Word {
    let w = word.get_or_insert(Word {
        text: String::new(),
        bare: false,
    });
    w.bare = false;
    w
}

fn push(word: &mut Option<Word>, c: char, bare: bool) {
    let w = word.get_or_insert(Word {
        text: String::new(),
        bare,
    });
    w.bare &= bare;
    w.text.push(c);
}

/// Reads the name after a `$` at `i`: `$TOKEN` and `${TOKEN}` become `{{TOKEN}}`.
fn variable(chars: &[char], i: usize, out: &mut String) -> usize {
    let braced = chars.get(i) == Some(&'{');
    let from = i + usize::from(braced);
    let name: String = chars[from..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
        .collect();
    let end = from + name.len();
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    if !named || braced && chars.get(end) != Some(&'}') {
        out.push('$');
        return i;
    }
    out.push_str(&format!("{{{{{name}}}}}"));
    end + usize::from(braced)
}

/// Reads the escape after a `\` at `i` in `$'…'`.
fn ansi_escape(chars: &[char], i: usize, out: &mut String) -> usize {
    let number = |from: usize, max: usize, radix: u32| {
        let digits: String = chars[from.min(chars.len())..]
            .iter()
            .take(max)
            .take_while(|c| c.is_digit(radix))
            .collect();
        (
            u32::from_str_radix(&digits, radix).ok(),
            from + digits.len(),
        )
    };
    let Some(&c) = chars.get(i) else { return i };
    let simple = match c {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        'a' => '\x07',
        'b' => '\x08',
        'e' | 'E' => '\x1b',
        'f' => '\x0c',
        'v' => '\x0b',
        '\\' | '\'' | '"' | '?' => c,
        'x' | 'u' | 'U' => {
            let max = match c {
                'x' => 2,
                'u' => 4,
                _ => 8,
            };
            let (Some(mut code), mut end) = number(i + 1, max, 16) else {
                out.extend(['\\', c]);
                return i + 1;
            };
            // JavaScript writes an emoji as two halves.
            if (0xd800..0xdc00).contains(&code)
                && chars.get(end) == Some(&'\\')
                && chars.get(end + 1) == Some(&'u')
            {
                if let (Some(low @ 0xdc00..0xe000), after) = number(end + 2, 4, 16) {
                    code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    end = after;
                }
            }
            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            return end;
        }
        '0'..='7' => {
            let (code, end) = number(i, 3, 8);
            out.extend(code.and_then(char::from_u32));
            return end;
        }
        _ => {
            out.extend(['\\', c]);
            return i + 1;
        }
    };
    out.push(simple);
    i + 1
}

/// What an option of curl's becomes.
#[derive(Clone, Copy)]
enum To {
    /// Only shapes curl's own output.
    Nothing,
    /// The same, and it takes a value.
    NothingOf,
    /// Hurl has nothing like it: a comment says so.
    LeftOut,
    LeftOutOf,
    /// `name: true` in [Options].
    Flag(&'static str),
    /// `name: value` in [Options].
    Value(&'static str),
    /// `name: value`, from seconds.
    Seconds(&'static str),
    /// Handled by [`Curl::set`]: with a value, or without.
    Own,
    OwnOf,
}

/// curl's options by their long name, with the letter for short.
const OPTIONS: &[(&str, char, To)] = {
    use To::*;
    &[
        ("abstract-unix-socket", ' ', LeftOutOf),
        ("anyauth", ' ', Own),
        ("append", 'a', LeftOut),
        ("aws-sigv4", ' ', Value("aws-sigv4")),
        ("basic", ' ', Nothing),
        ("buffer", ' ', Nothing),
        ("cacert", ' ', Value("cacert")),
        ("capath", ' ', LeftOutOf),
        ("cert", 'E', Value("cert")),
        ("cert-type", ' ', LeftOutOf),
        ("ciphers", ' ', LeftOutOf),
        ("compressed", ' ', Flag("compressed")),
        ("config", 'K', LeftOutOf),
        ("connect-timeout", ' ', Seconds("connect-timeout")),
        ("connect-to", ' ', Value("connect-to")),
        ("continue-at", 'C', LeftOutOf),
        ("cookie", 'b', OwnOf),
        ("cookie-jar", 'c', NothingOf),
        ("create-dirs", ' ', Nothing),
        ("curves", ' ', LeftOutOf),
        ("data", 'd', OwnOf),
        ("data-ascii", ' ', OwnOf),
        ("data-binary", ' ', OwnOf),
        ("data-raw", ' ', OwnOf),
        ("data-urlencode", ' ', OwnOf),
        ("digest", ' ', Flag("digest")),
        ("disable", 'q', Nothing),
        ("dump-header", 'D', NothingOf),
        ("expect100-timeout", ' ', NothingOf),
        ("fail", 'f', Nothing),
        ("fail-early", ' ', Nothing),
        ("fail-with-body", ' ', Nothing),
        ("form", 'F', OwnOf),
        ("form-string", ' ', OwnOf),
        ("get", 'G', Own),
        ("globoff", 'g', Nothing),
        ("head", 'I', Own),
        ("header", 'H', OwnOf),
        ("http0.9", ' ', Nothing),
        ("http1.0", '0', Flag("http1.0")),
        ("http1.1", ' ', Flag("http1.1")),
        ("http2", ' ', Flag("http2")),
        ("http2-prior-knowledge", ' ', Flag("http2-prior-knowledge")),
        ("http3", ' ', Flag("http3")),
        ("http3-only", ' ', Flag("http3")),
        ("include", 'i', Nothing),
        ("insecure", 'k', Flag("insecure")),
        ("interface", ' ', LeftOutOf),
        ("ipv4", '4', Flag("ipv4")),
        ("ipv6", '6', Flag("ipv6")),
        ("json", ' ', OwnOf),
        ("junk-session-cookies", 'j', Nothing),
        ("keepalive-time", ' ', NothingOf),
        ("key", ' ', Value("key")),
        ("key-type", ' ', LeftOutOf),
        ("limit-rate", ' ', OwnOf),
        ("location", 'L', Flag("location")),
        ("location-trusted", ' ', Flag("location-trusted")),
        ("max-filesize", ' ', LeftOutOf),
        ("max-redirs", ' ', Value("max-redirs")),
        ("max-time", 'm', Seconds("max-time")),
        ("negotiate", ' ', Flag("negotiate")),
        ("netrc", 'n', Flag("netrc")),
        ("netrc-file", ' ', Value("netrc-file")),
        ("netrc-optional", ' ', Flag("netrc-optional")),
        ("no-alpn", ' ', Nothing),
        ("no-buffer", 'N', Nothing),
        ("no-keepalive", ' ', Nothing),
        ("no-progress-meter", ' ', Nothing),
        ("no-sessionid", ' ', Nothing),
        ("noproxy", ' ', LeftOutOf),
        ("ntlm", ' ', Flag("ntlm")),
        ("oauth2-bearer", ' ', OwnOf),
        ("output", 'o', NothingOf),
        ("output-dir", ' ', NothingOf),
        ("parallel", 'Z', Nothing),
        ("pass", ' ', LeftOutOf),
        ("path-as-is", ' ', Flag("path-as-is")),
        ("pinnedpubkey", ' ', Value("pinnedpubkey")),
        ("post301", ' ', LeftOut),
        ("post302", ' ', LeftOut),
        ("post303", ' ', LeftOut),
        ("progress-bar", '#', Nothing),
        ("proto", ' ', NothingOf),
        ("proto-default", ' ', NothingOf),
        ("proto-redir", ' ', NothingOf),
        ("proxy", 'x', Value("proxy")),
        ("proxy-header", ' ', LeftOutOf),
        ("proxy-insecure", ' ', LeftOut),
        ("proxy-user", 'U', LeftOutOf),
        ("range", 'r', OwnOf),
        ("referer", 'e', OwnOf),
        ("remote-header-name", 'J', Nothing),
        ("remote-name", 'O', Nothing),
        ("remote-name-all", ' ', Nothing),
        ("remote-time", 'R', Nothing),
        ("request", 'X', OwnOf),
        ("request-target", ' ', LeftOutOf),
        ("resolve", ' ', Value("resolve")),
        ("retry", ' ', Value("retry")),
        ("retry-all-errors", ' ', Nothing),
        ("retry-connrefused", ' ', Nothing),
        ("retry-delay", ' ', Seconds("retry-interval")),
        ("retry-max-time", ' ', LeftOutOf),
        ("show-error", 'S', Nothing),
        ("silent", 's', Nothing),
        ("socks5", ' ', OwnOf),
        ("socks5-hostname", ' ', OwnOf),
        ("speed-limit", 'Y', LeftOutOf),
        ("speed-time", 'y', LeftOutOf),
        ("ssl-no-revoke", ' ', Nothing),
        ("ssl-reqd", ' ', Nothing),
        ("stderr", ' ', NothingOf),
        ("styled-output", ' ', Nothing),
        ("tcp-fastopen", ' ', Nothing),
        ("tcp-nodelay", ' ', Nothing),
        ("tls-max", ' ', Value("tls-max")),
        ("tlsv1", '1', OwnOf),
        ("tlsv1.0", ' ', Own),
        ("tlsv1.1", ' ', Own),
        ("tlsv1.2", ' ', Own),
        ("tlsv1.3", ' ', Own),
        ("tr-encoding", ' ', LeftOut),
        ("trace", ' ', NothingOf),
        ("trace-ascii", ' ', NothingOf),
        ("trace-time", ' ', Nothing),
        ("unix-socket", ' ', Value("unix-socket")),
        ("upload-file", 'T', OwnOf),
        ("url", ' ', OwnOf),
        ("url-query", ' ', OwnOf),
        ("user", 'u', Value("user")),
        ("user-agent", 'A', OwnOf),
        ("verbose", 'v', Nothing),
        ("write-out", 'w', NothingOf),
    ]
};

/// Data to send.
enum Data {
    Text(String),
    File(String),
}

enum Part {
    Text(String),
    File { path: String, kind: Option<String> },
}

/// What one command asks for.
#[derive(Default)]
struct Curl {
    urls: Vec<String>,
    method: Option<String>,
    head: bool,
    get: bool,
    headers: Vec<(String, String)>,
    cookies: Vec<String>,
    options: Vec<(&'static str, String)>,
    data: Vec<Data>,
    json: bool,
    form: Vec<(String, Part)>,
    upload: Option<String>,
    query: Vec<String>,
    /// What Hurl has no way to say.
    left_out: Vec<String>,
}

impl Curl {
    fn read(words: &[&str]) -> Result<Curl, String> {
        let mut curl = Curl::default();
        let mut words = words.iter();
        let mut only_urls = false;
        while let Some(&word) = words.next() {
            if only_urls || !word.starts_with('-') || word == "-" {
                curl.urls.push(word.to_string());
                continue;
            }
            if word == "--" {
                only_urls = true;
                continue;
            }
            let mut value = |name: &str| {
                let v = words.next().map(|v| v.to_string());
                v.ok_or_else(|| format!("{name} needs a value."))
            };
            if let Some(long) = word.strip_prefix("--") {
                let off = long.strip_prefix("no-").filter(|n| known(n).is_some());
                let Some((name, to)) = known(long) else {
                    if off.is_some() {
                        continue; // `--no-location`: as it is without it.
                    }
                    return Err(format!(
                        "{word} is not an option of curl's that can be converted."
                    ));
                };
                let value = match takes_value(to) {
                    true => value(word)?,
                    false => String::new(),
                };
                curl.set(name, to, value)?;
                continue;
            }
            // `-sSXPOST`: letters, then the value of the last one.
            for (at, letter) in word[1..].char_indices() {
                let found = OPTIONS
                    .iter()
                    .find(|(_, s, _)| *s == letter && letter != ' ');
                // `-1`: TLS 1 or later, which every version is.
                if letter == '1' || letter == '2' || letter == '3' {
                    continue;
                }
                let Some((name, _, to)) = found else {
                    return Err(format!(
                        "-{letter} is not an option of curl's that can be converted."
                    ));
                };
                if !takes_value(*to) {
                    curl.set(name, *to, String::new())?;
                    continue;
                }
                let rest = &word[1 + at + letter.len_utf8()..];
                let value = match rest {
                    "" => value(&format!("-{letter}"))?,
                    r => r.to_string(),
                };
                curl.set(name, *to, value)?;
                break;
            }
        }
        if curl.urls.is_empty() {
            return Err("it has no URL.".to_string());
        }
        Ok(curl)
    }

    fn option(&mut self, name: &'static str, value: String) {
        self.options
            .retain(|(n, _)| *n != name || matches!(name, "resolve" | "connect-to"));
        self.options.push((name, value));
    }

    fn set(&mut self, name: &'static str, to: To, value: String) -> Result<(), String> {
        match to {
            To::Nothing | To::NothingOf => {}
            To::LeftOut => self.left_out.push(format!("--{name}")),
            To::LeftOutOf => self.left_out.push(format!("--{name} {value}")),
            To::Flag(option) => self.option(option, "true".to_string()),
            To::Value(option) => self.option(option, value),
            To::Seconds(option) => {
                let text = match value.parse::<f64>() {
                    Ok(s) if s.fract() == 0.0 => format!("{s}s"),
                    Ok(s) => format!("{}ms", (s * 1000.0).round()),
                    Err(_) if value.starts_with("{{") => value,
                    Err(_) => return Err(format!("--{name} {value} is not a number of seconds.")),
                };
                self.option(option, text);
            }
            To::Own | To::OwnOf => self.set_own(name, value)?,
        }
        Ok(())
    }

    fn set_own(&mut self, name: &'static str, value: String) -> Result<(), String> {
        let file = |v: &str| v.strip_prefix('@').map(str::to_string);
        match name {
            "url" => self.urls.push(value),
            "request" => self.method = Some(value),
            "head" => self.head = true,
            "get" => self.get = true,
            "header" => match (value.split_once(':'), value.strip_suffix(';')) {
                _ if value.starts_with('@') => self.left_out.push(format!("--header {value}")),
                // `Name:` removes a header that curl adds by itself.
                (Some((_, v)), _) if v.trim().is_empty() => {}
                (Some((n, v)), _) => self.headers.push((n.trim().into(), v.trim().into())),
                (None, Some(n)) => self.headers.push((n.trim().into(), String::new())),
                (None, None) => {
                    return Err(format!("the header \"{value}\" has no colon: Name: value"))
                }
            },
            "user-agent" => self.headers.push(("User-Agent".into(), value)),
            "referer" => {
                let referer = value.trim_end_matches(";auto").to_string();
                if !referer.is_empty() {
                    self.headers.push(("Referer".into(), referer));
                }
            }
            "range" => self
                .headers
                .push(("Range".into(), format!("bytes={value}"))),
            "oauth2-bearer" => self
                .headers
                .push(("Authorization".into(), format!("Bearer {value}"))),
            // Without a `=` it names a file to read cookies from.
            "cookie" if value.contains('=') => self.cookies.push(value),
            "cookie" if value.is_empty() => {}
            "cookie" => self.left_out.push(format!("--cookie {value}")),
            "anyauth" => self.left_out.push("--anyauth".into()),
            "limit-rate" => {
                let (number, unit) = match value.char_indices().last() {
                    Some((i, u)) if u.is_ascii_alphabetic() => {
                        (&value[..i], u.to_ascii_lowercase())
                    }
                    _ => (value.as_str(), 'b'),
                };
                let unit: f64 = match unit {
                    'k' => 1024.0,
                    'm' => 1048576.0,
                    'g' => 1073741824.0,
                    _ => 1.0,
                };
                let n: f64 = number
                    .parse()
                    .map_err(|_| format!("--limit-rate {value} is not a speed."))?;
                self.option("limit-rate", format!("{}", (n * unit).round()));
            }
            "socks5" => self.option("proxy", format!("socks5://{value}")),
            "socks5-hostname" => self.option("proxy", format!("socks5h://{value}")),
            "tlsv1.0" | "tlsv1.1" | "tlsv1.2" | "tlsv1.3" => {
                self.option("tls-min", name["tlsv".len()..].to_string())
            }
            "data" | "data-ascii" | "data-binary" => self.data.push(match file(&value) {
                Some(f) => Data::File(f),
                None => Data::Text(value),
            }),
            "data-raw" => self.data.push(Data::Text(value)),
            "json" => {
                self.json = true;
                self.data.push(match file(&value) {
                    Some(f) => Data::File(f),
                    None => Data::Text(value),
                });
            }
            "data-urlencode" => match encoded_pair(&value) {
                Some(pair) => self.data.push(Data::Text(pair)),
                None => self.left_out.push(format!("--data-urlencode {value}")),
            },
            "url-query" => match value.strip_prefix('+') {
                Some(raw) => self.query.push(raw.to_string()),
                None => match encoded_pair(&value) {
                    Some(pair) => self.query.push(pair),
                    None => self.left_out.push(format!("--url-query {value}")),
                },
            },
            "upload-file" => self.upload = Some(value),
            "form" | "form-string" => {
                let (key, content) = value
                    .split_once('=')
                    .ok_or_else(|| format!("--{name} \"{value}\" is not name=value."))?;
                let part = match content.strip_prefix('@') {
                    Some(f) if name == "form" => {
                        let mut attributes = f.split(';');
                        let path = unquoted(attributes.next().unwrap_or_default());
                        let mut kind = None;
                        for a in attributes {
                            match a.trim().split_once('=') {
                                Some(("type", t)) => kind = Some(t.to_string()),
                                _ => self.left_out.push(format!("--form {key}=…;{}", a.trim())),
                            }
                        }
                        Part::File { path, kind }
                    }
                    _ if name == "form" && content.starts_with('<') => {
                        self.left_out.push(format!("--form {value}"));
                        return Ok(());
                    }
                    _ if name == "form" => Part::Text(match content.split_once(";type=") {
                        Some((text, kind)) => {
                            self.left_out.push(format!("--form {key}=…;type={kind}"));
                            unquoted(text)
                        }
                        None => unquoted(content),
                    }),
                    _ => Part::Text(content.to_string()),
                };
                self.form.push((key.to_string(), part));
            }
            _ => unreachable!("{name} has no conversion"),
        }
        Ok(())
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The requests, one for each URL.
    fn write(mut self) -> Result<Vec<String>, String> {
        let mut data = String::new();
        let mut from_file = None;
        for d in &self.data {
            match d {
                Data::Text(t) => {
                    if !data.is_empty() && !self.json {
                        data.push('&');
                    }
                    data.push_str(t);
                }
                Data::File(f) => from_file = Some(f.clone()),
            }
        }
        if from_file.is_some() && (self.data.len() > 1 || self.get) {
            return Err(
                "it sends a file together with other data, which a Hurl request can't.".into(),
            );
        }
        if from_file.as_deref() == Some("-") || self.upload.as_deref() == Some("-") {
            return Err("it sends what it reads from a pipe. Give Hurl a file instead.".into());
        }
        if self.get && !data.is_empty() {
            self.query.push(std::mem::take(&mut data));
        }
        let sends = !self.get && !self.data.is_empty();
        if sends && self.json {
            for (n, v) in [
                ("Content-Type", "application/json"),
                ("Accept", "application/json"),
            ] {
                if self.header(n).is_none() {
                    self.headers.push((n.into(), v.into()));
                }
            }
        }

        let method = self.method.clone().unwrap_or_else(|| {
            let method = match () {
                _ if self.head => "HEAD",
                _ if self.upload.is_some() => "PUT",
                _ if sends || !self.form.is_empty() => "POST",
                _ => "GET",
            };
            method.to_string()
        });

        const FORM: &str = "application/x-www-form-urlencoded";
        let kind = self.header("content-type").map(str::to_string);
        let is_form = kind
            .as_deref()
            .is_none_or(|k| k.to_lowercase().starts_with(FORM));
        let pairs = (sends && from_file.is_none() && is_form)
            .then(|| form_pairs(&data))
            .flatten();
        let mut head = String::new();
        for (name, value) in &self.headers {
            // [Form] sets it.
            if pairs.is_some() && name.eq_ignore_ascii_case("content-type") && value == FORM {
                continue;
            }
            line(&mut head, &key(name), value);
        }
        if sends && kind.is_none() && pairs.is_none() {
            line(&mut head, "Content-Type", FORM);
        }
        // A `Cookie` header wins over `-b`, as in curl.
        if !self.cookies.is_empty() && self.header("cookie").is_none() {
            line(&mut head, "Cookie", &self.cookies.join("; "));
        }
        if !self.options.is_empty() {
            head.push_str("[Options]\n");
            for (name, value) in &self.options {
                line(&mut head, name, value);
            }
        }
        if !self.form.is_empty() {
            head.push_str("[Multipart]\n");
            for (name, part) in &self.form {
                match part {
                    Part::Text(t) => line(&mut head, &key(name), t),
                    Part::File { path, kind } => {
                        let kind = kind.as_ref().map(|k| format!(" {k}")).unwrap_or_default();
                        head.push_str(&format!("{}: file,{};{kind}\n", key(name), file_name(path)));
                    }
                }
            }
        }
        // The first body that Hurl reads: JSON as it is, else text.
        let mut bodies = Vec::new();
        if let Some(pairs) = &pairs {
            let mut form = String::from("[Form]\n");
            for (name, value) in pairs {
                line(&mut form, &key(name), value);
            }
            bodies.push(form);
        }
        if let Some(f) = from_file.as_ref().or(self.upload.as_ref()) {
            bodies.push(format!("file,{};\n", file_name(f)));
        } else if sends && !data.is_empty() {
            if serde_json::from_str::<serde_json::Value>(&data).is_ok_and(|v| !v.is_string()) {
                bodies.push(format!("{}\n", data.trim()));
            }
            bodies.push(text_body(&data));
        } else if bodies.is_empty() {
            bodies.push(String::new());
        }

        let mut requests = Vec::new();
        for url in &self.urls {
            let mut start = String::new();
            for what in &self.left_out {
                let what = what.replace(['\n', '\r'], " ");
                start.push_str(&format!("# Left out, Hurl has nothing like it: {what}\n"));
            }
            start.push_str(&format!(
                "{method} {}\n{head}",
                request_url(url, &self.query)
            ));
            let request = bodies
                .iter()
                .map(|body| format!("{start}{body}"))
                .find(|r| {
                    hurl_core::parser::parse_hurl_file(r).is_ok_and(|f| f.entries.len() == 1)
                });
            requests.push(request.ok_or_else(|| {
                format!("{method} {url} has something that a Hurl request can't.")
            })?);
        }
        Ok(requests)
    }
}

fn known(name: &str) -> Option<(&'static str, To)> {
    OPTIONS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(n, _, to)| (*n, *to))
}

fn takes_value(to: To) -> bool {
    matches!(
        to,
        To::NothingOf | To::LeftOutOf | To::Value(_) | To::Seconds(_) | To::OwnOf
    )
}

/// `"a b"` in a `--form` value as `a b`.
fn unquoted(text: &str) -> String {
    match text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        Some(t) => t.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => text.to_string(),
    }
}

/// What `--data-urlencode` sends: `name=text`, `=text` and `text` with the text encoded.
/// `None` when the text comes from a file.
fn encoded_pair(value: &str) -> Option<String> {
    match value.split_once('=') {
        Some(("", text)) => Some(encoded(text)),
        Some((name, text)) => Some(format!("{name}={}", encoded(text))),
        None if value.contains('@') => None,
        None => Some(encoded(value)),
    }
}

/// Percent-encodes `text`, except its templates.
fn encoded(text: &str) -> String {
    map_text(text, |t| {
        t.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    })
}

/// Applies `change` to the text around the `{{…}}` templates of `text`.
fn map_text(text: &str, change: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else {
            break;
        };
        out.push_str(&change(&rest[..start]));
        out.push_str(&rest[start..start + len + 2]);
        rest = &rest[start + len + 2..];
    }
    out + &change(rest)
}

/// The rows of a [Form] that sends `data`; `None` when it isn't made of `name=value` pairs.
/// Hurl encodes the values and sends the names as they are.
fn form_pairs(data: &str) -> Option<Vec<(String, String)>> {
    if data.is_empty() {
        return None;
    }
    data.split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=')?;
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_.~%+[]".contains(c);
            if name.is_empty() || !name.chars().all(plain) || value.contains(['\n', '\r']) {
                return None;
            }
            let value = value.replace('+', " ");
            let mut valid = true;
            let decoded = decode(&value).unwrap_or_else(|| {
                valid = false;
                value.clone()
            });
            // Hurl drops spaces at the ends of a value.
            valid &= decoded.trim() == decoded && !decoded.contains(char::is_control);
            valid.then_some((name.to_string(), decoded))
        })
        .collect()
}

/// Percent-decodes `text`; `None` when that gives no text.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A body that is sent exactly as `text`. A ``` block adds a line break at its end.
fn text_body(text: &str) -> String {
    let block = text.ends_with('\n') && !text.contains("```") && !text.contains('\r');
    if block {
        return format!("```\n{text}```\n");
    }
    let mut out = String::from("`");
    for c in text.chars() {
        match c {
            '`' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out + "`\n"
}

/// The address as Hurl takes it: without its `#fragment`, which is never sent, and with what
/// can't be in a URL encoded.
fn request_url(url: &str, query: &[String]) -> String {
    let url = url.trim();
    let url = url.split_once('#').map_or(url, |(u, _)| u);
    let mut url = map_text(url, |t| {
        t.chars()
            .map(|c| match c {
                ' ' | '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}' => {
                    format!("%{:02X}", c as u32)
                }
                c => c.to_string(),
            })
            .collect()
    });
    // curl tries HTTP for an address without a scheme.
    if !url.contains("://") && !url.starts_with("{{") {
        url.insert_str(0, "http://");
    }
    for q in query {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&q.replace(' ', "%20"));
    }
    url
}

fn line(out: &mut String, key: &str, value: &str) {
    let value = value
        .trim()
        .replace('\\', "\\\\")
        .replace('#', "\\#")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    out.push_str(format!("{key}: {value}").trim_end());
    out.push('\n');
}

/// A name with what Hurl doesn't take in one escaped.
pub fn key(name: &str) -> String {
    map_text(name, |t| {
        t.chars()
            .enumerate()
            .map(|(i, c)| match c {
                ':' | '#' | '\\' => format!("\\{c}"),
                '[' if i == 0 => "\\u{5b}".to_string(),
                c if c.is_alphanumeric() || "_-.[]@$".contains(c) => c.to_string(),
                c => format!("\\u{{{:x}}}", c as u32),
            })
            .collect()
    })
}

fn file_name(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if matches!(c, '\\' | ';' | '#' | ' ') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_a_browser_copy_as_curl() {
        let curl = r#"curl 'https://api.example.com/users?page=2' \
  -H 'accept: application/json' \
  -H 'authorization: Bearer abc' \
  -b 'session=xyz' \
  --data-raw '{"name":"Ada -s"}' \
  --compressed -sS"#;
        let hurl = to_hurl(curl).unwrap();
        assert!(
            hurl.starts_with("POST https://api.example.com/users"),
            "{hurl}"
        );
        assert!(hurl.contains("accept: application/json"), "{hurl}");
        assert!(hurl.contains("Ada -s"), "quoted text kept: {hurl}");
        assert!(hurl.contains("compressed: true"), "{hurl}");
        // The result is a Hurl file Hurl parses.
        hurl_core::parser::parse_hurl_file(&hurl).unwrap();
    }

    #[test]
    fn several_commands_and_prompts() {
        let hurl =
            to_hurl("$ curl https://a.example/x\n$ curl -X DELETE https://a.example/y\n").unwrap();
        assert!(hurl.contains("GET https://a.example/x"));
        assert!(hurl.contains("DELETE https://a.example/y"));
    }

    #[test]
    fn refuses_with_a_reason() {
        assert!(to_hurl("").is_err());
        let e = to_hurl("curl --bogus-flag https://x").unwrap_err();
        assert!(e.contains("line 1"), "{e}");
        assert!(to_hurl("wget https://x").is_err());
    }

    /// The one request `curl` becomes, which Hurl parses.
    fn one(curl: &str) -> String {
        let hurl = to_hurl(curl).unwrap_or_else(|e| panic!("{curl}\n{e}"));
        hurl_core::parser::parse_hurl_file(&hurl).unwrap();
        hurl
    }

    #[test]
    fn reads_quotes_as_a_shell_does() {
        assert_eq!(
            one(r#"curl 'http://a.dev' -H 'content-type: application/json' -d '{"a": "it'\''s"}'"#),
            "POST http://a.dev\ncontent-type: application/json\n{\"a\": \"it's\"}\n"
        );
        // Chrome writes this one when the text has a line break or a `!`.
        assert_eq!(
            one(
                r#"curl http://a.dev -H 'Content-Type: text/plain' --data-raw $'a\u0021\nb\'\ud83d\ude00\x41'"#
            ),
            "POST http://a.dev\nContent-Type: text/plain\n`a!\\nb'😀A`\n"
        );
        assert!(to_hurl("curl http://a.dev -H \"unclosed").is_err());
        // An address without quotes, a comment, output that goes elsewhere.
        assert_eq!(
            one("# users\ncurl http://a.dev/x?a=1&b=2#top 2>/dev/null | jq . && echo done"),
            "GET http://a.dev/x?a=1&b=2\n"
        );
    }

    #[test]
    fn reads_what_a_browser_copies_for_windows() {
        let curl = "curl ^\"https://a.dev/x?a=1^&b=2^\" ^\n  -H ^\"accept: */*^\" ^\n  -H ^\"content-type: application/json^\" ^\n  --data-raw ^\"^{^\\^\"a^\\^\":^\\^\"$x^\\^\"^}^\"";
        assert_eq!(
            one(curl),
            "POST https://a.dev/x?a=1&b=2\naccept: */*\ncontent-type: application/json\n{\"a\":\"$x\"}\n"
        );
    }

    #[test]
    fn reads_what_docs_show_for_powershell() {
        assert_eq!(
            one("curl.exe https://a.dev/x `\r\n  -H \"Authorization: Bearer $env:TOKEN\" `\n  -d '{\"a\": 1}' -H 'content-type: application/json'"),
            "POST https://a.dev/x\nAuthorization: Bearer {{TOKEN}}\ncontent-type: application/json\n{\"a\": 1}\n"
        );
    }

    #[test]
    fn shell_variables_become_hurl_variables() {
        assert_eq!(
            one(r#"curl -H "Authorization: Bearer $TOKEN" "$HOST/users/${ID}" -H 'X: $5'"#),
            "GET {{HOST}}/users/{{ID}}\nAuthorization: Bearer {{TOKEN}}\nX: $5\n"
        );
    }

    #[test]
    fn converts_forms_uploads_and_queries() {
        assert_eq!(
            one(r#"curl http://a.dev -d 'a=%26&b[]=x+y' --data-urlencode 'c=1 & 2'"#),
            "POST http://a.dev\n[Form]\na: &\nb[]: x y\nc: 1 & 2\n"
        );
        assert_eq!(
            one(r#"curl http://a.dev -F 'f=@"a b.png";type=image/png' -F 'n=#1'"#),
            "POST http://a.dev\n[Multipart]\nf: file,a\\ b.png; image/png\nn: \\#1\n"
        );
        assert_eq!(
            one("curl -G a.dev/q?z=1 -d a=1 --data-urlencode 'b=c d'"),
            "GET http://a.dev/q?z=1&a=1&b=c%20d\n"
        );
        assert_eq!(
            one("curl -T a.txt http://a.dev"),
            "PUT http://a.dev\nfile,a.txt;\n"
        );
        assert_eq!(
            one("curl --json '{}' http://a.dev"),
            "POST http://a.dev\nContent-Type: application/json\nAccept: application/json\n{}\n"
        );
    }

    #[test]
    fn converts_options_and_names_what_it_leaves_out() {
        assert_eq!(
            one("curl -sSkLXPUT -A me -u a:b#c -m 1.5 --tlsv1.2 --limit-rate 2k --ciphers X -o /dev/null http://a.dev"),
            "# Left out, Hurl has nothing like it: --ciphers X\nPUT http://a.dev\nUser-Agent: me\n[Options]\ninsecure: true\nlocation: true\nuser: a:b\\#c\nmax-time: 1500ms\ntls-min: 1.2\nlimit-rate: 2048\n"
        );
    }

    #[test]
    fn a_body_is_sent_as_it_is() {
        let body = |data: &str| {
            one(&format!(
                "curl a.dev -H 'Content-Type: text/plain' -d '{data}'"
            ))
        };
        assert!(body("```").ends_with("\n`\\`\\`\\``\n"));
        assert!(body("a\nb").ends_with("\n`a\\nb`\n"));
        assert!(body("a\nb\n").ends_with("\n```\na\nb\n```\n"));
        assert!(body("\\u0041").ends_with("\n`\\\\u0041`\n"));
    }

    #[test]
    fn every_url_and_next_is_a_request() {
        let hurl =
            to_hurl("curl http://a.dev/1 http://a.dev/2 --next -X PUT http://a.dev/3").unwrap();
        assert_eq!(
            hurl,
            "GET http://a.dev/1\n\nGET http://a.dev/2\n\nPUT http://a.dev/3\n"
        );
        assert!(to_hurl("curl -s").unwrap_err().contains("no URL"));
        assert!(to_hurl("curl http://a.dev -d @-")
            .unwrap_err()
            .contains("pipe"));
    }
}
