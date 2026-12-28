//! Command-level shell policy modeled after Codex `execpolicy`: tokenize each
//! command segment and decide Allow / Ask / Deny from prefix rules.

/// Decision for one shell command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellDecision {
    Allow,
    Ask,
    Deny,
}

/// Prefix-rule policy. Deny wins over allow; any unknown or dynamic command
/// (substitution, redirection, unparseable quoting) requires approval.
#[derive(Debug, Clone)]
pub struct ShellPolicy {
    allow: Vec<Vec<String>>,
    deny: Vec<Vec<String>>,
}

impl Default for ShellPolicy {
    fn default() -> Self {
        Self {
            allow: vec![
                words(&["ls"]),
                words(&["dir"]),
                words(&["pwd"]),
                words(&["cat"]),
                words(&["head"]),
                words(&["tail"]),
                words(&["wc"]),
                words(&["rg"]),
                words(&["grep"]),
                words(&["find"]),
                words(&["file"]),
                words(&["type"]),
                words(&["where"]),
                words(&["findstr"]),
                words(&["more"]),
                words(&["tree"]),
                words(&["ver"]),
                words(&["git", "status"]),
                words(&["git", "diff"]),
                words(&["git", "log"]),
                words(&["git", "show"]),
                words(&["git", "branch"]),
                words(&["git", "rev-parse"]),
                words(&["git", "ls-files"]),
                words(&["git", "blame"]),
            ],
            deny: vec![
                words(&["sudo"]),
                words(&["shutdown"]),
                words(&["reboot"]),
                words(&["mkfs"]),
                words(&["dd"]),
                words(&["format"]),
                words(&["git", "push", "--force"]),
                words(&["git", "push", "-f"]),
                words(&["git", "reset", "--hard"]),
                words(&["rm", "-rf", "/"]),
                words(&["rm", "-fr", "/"]),
                words(&["rm", "-rf", "~"]),
                words(&["rm", "-rf", "*"]),
            ],
        }
    }
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

impl ShellPolicy {
    /// Build a custom policy from token-prefix rules.
    pub fn new(
        allow: impl IntoIterator<Item = Vec<String>>,
        deny: impl IntoIterator<Item = Vec<String>>,
    ) -> Self {
        Self {
            allow: allow.into_iter().filter(|rule| !rule.is_empty()).collect(),
            deny: deny.into_iter().filter(|rule| !rule.is_empty()).collect(),
        }
    }

    /// Evaluate one raw command string.
    pub fn evaluate(&self, command: &str) -> ShellDecision {
        let parsed = parse_command(command);
        if parsed.segments.is_empty() {
            return ShellDecision::Ask;
        }
        if parsed
            .segments
            .iter()
            .any(|segment| self.matches(&self.deny, segment))
        {
            return ShellDecision::Deny;
        }
        if parsed.dynamic || parsed.redirection || parsed.syntax_error {
            return ShellDecision::Ask;
        }
        let mut decision = ShellDecision::Allow;
        for segment in &parsed.segments {
            if self.matches(&self.allow, segment) {
                continue;
            }
            if self.matches(&self.deny, segment) {
                return ShellDecision::Deny;
            }
            decision = ShellDecision::Ask;
        }
        decision
    }

    fn matches(&self, rules: &[Vec<String>], segment: &[String]) -> bool {
        rules.iter().any(|rule| {
            segment
                .get(..rule.len())
                .is_some_and(|prefix| prefix == rule.as_slice())
        })
    }
}

struct Parsed {
    segments: Vec<Vec<String>>,
    redirection: bool,
    dynamic: bool,
    syntax_error: bool,
}

fn parse_command(command: &str) -> Parsed {
    let mut parsed = Parsed {
        segments: Vec::new(),
        redirection: false,
        dynamic: false,
        syntax_error: false,
    };
    let mut current: Vec<String> = Vec::new();
    let mut token = String::new();
    let mut has_token = false;
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            match (active, ch) {
                ('\'', '\'') => quote = None,
                ('"', '"') => quote = None,
                ('"', '\\') => {
                    if let Some(next) = chars.next() {
                        token.push(next);
                    }
                }
                ('"', '$') | ('"', '`') => {
                    parsed.dynamic = true;
                    token.push(ch);
                }
                ('\'', _) => token.push(ch),
                (_, _) => token.push(ch),
            }
            has_token = true;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                has_token = true;
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    token.push(next);
                    has_token = true;
                }
            }
            ' ' | '\t' | '\r' => {
                if has_token {
                    current.push(std::mem::take(&mut token));
                    has_token = false;
                }
            }
            '\n' | ';' | '|' | '&' => {
                if has_token {
                    current.push(std::mem::take(&mut token));
                    has_token = false;
                }
                if !current.is_empty() {
                    parsed.segments.push(std::mem::take(&mut current));
                }
                if ch == '|' && chars.peek() == Some(&'|') {
                    chars.next();
                }
                if ch == '&' && chars.peek() == Some(&'&') {
                    chars.next();
                }
            }
            '>' | '<' => {
                if has_token {
                    current.push(std::mem::take(&mut token));
                    has_token = false;
                }
                if !current.is_empty() {
                    parsed.segments.push(std::mem::take(&mut current));
                }
                if ch == '>' {
                    parsed.redirection = true;
                }
                if chars.peek().is_some_and(|next| *next == ch) {
                    chars.next();
                }
            }
            '(' | ')' => {
                parsed.syntax_error = true;
                has_token = true;
                token.push(ch);
            }
            '$' | '`' => {
                parsed.dynamic = true;
                has_token = true;
                token.push(ch);
            }
            _ => {
                has_token = true;
                token.push(ch);
            }
        }
    }
    if quote.is_some() {
        parsed.syntax_error = true;
    }
    if has_token {
        current.push(token);
    }
    if !current.is_empty() {
        parsed.segments.push(current);
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_safe_prefixes_and_pipelines() {
        let policy = ShellPolicy::default();
        assert_eq!(policy.evaluate("ls"), ShellDecision::Allow);
        assert_eq!(policy.evaluate("git status"), ShellDecision::Allow);
        assert_eq!(policy.evaluate("git diff --stat"), ShellDecision::Allow);
        assert_eq!(
            policy.evaluate("git status | head -5"),
            ShellDecision::Allow
        );
        assert_eq!(policy.evaluate("rg 'fn main' src"), ShellDecision::Allow);
    }

    #[test]
    fn denies_dangerous_commands_even_when_chained() {
        let policy = ShellPolicy::default();
        assert_eq!(policy.evaluate("rm -rf /"), ShellDecision::Deny);
        assert_eq!(
            policy.evaluate("git status && sudo rm foo"),
            ShellDecision::Deny
        );
        assert_eq!(
            policy.evaluate("git push --force origin main"),
            ShellDecision::Deny
        );
        assert_eq!(
            policy.evaluate("git reset --hard HEAD~1"),
            ShellDecision::Deny
        );
    }

    #[test]
    fn unknown_dynamic_and_redirection_require_approval() {
        let policy = ShellPolicy::default();
        assert_eq!(policy.evaluate("cargo test"), ShellDecision::Ask);
        assert_eq!(policy.evaluate("echo $(cat secret)"), ShellDecision::Ask);
        assert_eq!(policy.evaluate("cat file > out.txt"), ShellDecision::Ask);
        assert_eq!(policy.evaluate("`whoami`"), ShellDecision::Ask);
    }

    #[test]
    fn options_do_not_bypass_program_prefixes() {
        let policy = ShellPolicy::default();
        assert_eq!(policy.evaluate("git -C . status"), ShellDecision::Ask);
        assert_eq!(policy.evaluate("ls -la"), ShellDecision::Allow);
    }
}
