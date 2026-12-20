use crate::command::{parse_cmd_args, CmdArgs, ParseCmdError, ParseOptions};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellExpr {
    Empty,
    Command(CmdArgs),
    Pipe(Vec<ShellExpr>),
    And(Vec<ShellExpr>),
    Or(Vec<ShellExpr>),
    Seq(Vec<ShellExpr>),
}

impl ShellExpr {
    pub fn visit_commands<'a>(&'a self, f: &mut impl FnMut(&'a CmdArgs)) {
        match self {
            ShellExpr::Empty => {}
            ShellExpr::Command(cmd) => f(cmd),
            ShellExpr::Pipe(items)
            | ShellExpr::And(items)
            | ShellExpr::Or(items)
            | ShellExpr::Seq(items) => {
                for item in items {
                    item.visit_commands(f);
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, ShellExpr::Empty)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    AndAnd,
    OrOr,
    Pipe,
    LParen,
    RParen,
    Semi,
    Newline,
}

fn is_reserved_unquoted(c: char) -> bool {
    matches!(
        c,
        '(' | ')' | '$' | '~' | '&' | '?' | '*' | '!' | '\\' | '|' | '<' | '>' | '`' | '\'' | '"' | '#' | '\n'
    )
}

fn is_word_boundary(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(ch) => {
            ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '(' | ')' | '#')
        }
    }
}

fn lex_shell(input: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\r' => {
                i += 1;
            }
            '\n' => {
                tokens.push(Token::Newline);
                i += 1;
            }
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                if i < chars.len() && chars[i] == '\n' {
                    tokens.push(Token::Newline);
                    i += 1;
                }
            }
            ';' => {
                tokens.push(Token::Semi);
                i += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            '|' => {
                if i + 1 < chars.len() && chars[i + 1] == '|' {
                    tokens.push(Token::OrOr);
                    i += 2;
                } else {
                    tokens.push(Token::Pipe);
                    i += 1;
                }
            }
            '&' => {
                if i + 1 < chars.len() && chars[i + 1] == '&' {
                    tokens.push(Token::AndAnd);
                    i += 2;
                } else {
                    return Err("Unexpected '&'. Did you mean '&&'?".to_string());
                }
            }
            '\\' => {
                // Line continuation only: whitespace, optional `# comment` (after whitespace), then newline.
                i += 1;
                let mut saw_ws = false;
                while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\r') {
                    saw_ws = true;
                    i += 1;
                }
                if i < chars.len() && chars[i] == '#' {
                    if !saw_ws {
                        return Err("Unexpected '\\#' without space before comment".to_string());
                    }
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                if i < chars.len() && chars[i] == '\n' {
                    i += 1;
                } else {
                    return Err("Backslash '\\' is only allowed for line continuation before a newline".to_string());
                }
            }
            '\'' | '"' => {
                let quote = c;
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != quote {
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(format!("Unclosed quote {quote}"));
                }
                let word: String = chars[start..i].iter().collect();
                i += 1; // skip closing quote
                let next = chars.get(i).copied();
                if !is_word_boundary(next) {
                    return Err(format!(
                        "Quote must be followed by whitespace or operator, found '{}'",
                        next.unwrap()
                    ));
                }
                tokens.push(Token::Word(word));
            }
            _ => {
                // Bare word. Exact "~=" is allowed as a special operator for `test`.
                if c == '~' && i + 1 < chars.len() && chars[i + 1] == '=' && is_word_boundary(chars.get(i + 2).copied()) {
                    tokens.push(Token::Word("~=".to_string()));
                    i += 2;
                    continue;
                }
                let mut word = String::new();
                while i < chars.len() && !chars[i].is_whitespace() {
                    let ch = chars[i];
                    if matches!(ch, ';' | '|' | '&' | '(' | ')') {
                        break;
                    }
                    if ch == '\'' || ch == '"' {
                        return Err("Quote must be preceded by whitespace or operator".to_string());
                    }
                    if is_reserved_unquoted(ch) {
                        return Err(format!(
                            "Reserved character '{ch}' is disallowed in unquoted argument. Quote the argument if you want it literally"
                        ));
                    }
                    word.push(ch);
                    i += 1;
                }
                tokens.push(Token::Word(word));
            }
        }
    }

    Ok(tokens)
}

pub fn parse_shell_expr(
    raw: &str,
    allow_exec_and_forget: bool,
    allow_eval: bool,
) -> Result<ShellExpr, String> {
    if allow_exec_and_forget {
        if let Some(rest) = raw.strip_prefix("exec-and-forget") {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                return Ok(ShellExpr::Command(CmdArgs::ExecAndForget {
                    script: rest.trim_start().to_string(),
                }));
            }
        }
    }

    let tokens = lex_shell(raw)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        allow_exec_and_forget,
        allow_eval,
    };
    parser.parse_root()
}

pub fn parse_shell_seq(
    raws: &[String],
    allow_exec_and_forget: bool,
    allow_eval: bool,
) -> Result<ShellExpr, String> {
    let mut exprs = Vec::new();
    for raw in raws {
        let expr = parse_shell_expr(raw, allow_exec_and_forget, allow_eval)?;
        if !expr.is_empty() {
            exprs.push(expr);
        }
    }
    match exprs.len() {
        0 => Ok(ShellExpr::Empty),
        1 => Ok(exprs.into_iter().next().unwrap()),
        _ => Ok(ShellExpr::Seq(exprs)),
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    allow_exec_and_forget: bool,
    allow_eval: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Token::Newline)) {
            self.pos += 1;
        }
    }

    fn parse_root(&mut self) -> Result<ShellExpr, String> {
        self.skip_newlines();
        if self.peek().is_none() {
            return Ok(ShellExpr::Empty);
        }
        let expr = self.parse_seq()?;
        self.skip_newlines();
        if let Some(tok) = self.peek() {
            return Err(format!("Unexpected token '{tok:?}'"));
        }
        Ok(expr)
    }

    fn parse_seq(&mut self) -> Result<ShellExpr, String> {
        self.skip_newlines();
        let mut items = vec![self.parse_or()?];

        loop {
            let mut saw_semi = false;
            let mut saw_newline = false;
            while let Some(tok) = self.peek() {
                match tok {
                    Token::Semi => {
                        saw_semi = true;
                        self.pos += 1;
                    }
                    Token::Newline => {
                        saw_newline = true;
                        self.pos += 1;
                    }
                    _ => break,
                }
            }
            if !saw_semi && !saw_newline {
                break;
            }
            match self.peek() {
                None | Some(Token::RParen) => break,
                Some(Token::AndAnd) | Some(Token::OrOr) | Some(Token::Pipe) => {
                    return Err("Operator '&&', '||', or '|' cannot start a new line without '\\' continuation".to_string());
                }
                _ => {
                    if !saw_semi {
                        return Err("Commands must be separated by ';'".to_string());
                    }
                    items.push(self.parse_or()?);
                }
            }
        }

        if items.len() == 1 {
            Ok(items.into_iter().next().unwrap())
        } else {
            Ok(ShellExpr::Seq(items))
        }
    }

    fn parse_or(&mut self) -> Result<ShellExpr, String> {
        let mut items = vec![self.parse_and()?];
        while matches!(self.peek(), Some(Token::OrOr)) {
            self.pos += 1;
            self.skip_newlines();
            items.push(self.parse_and()?);
        }
        if items.len() == 1 {
            Ok(items.into_iter().next().unwrap())
        } else {
            Ok(ShellExpr::Or(items))
        }
    }

    fn parse_and(&mut self) -> Result<ShellExpr, String> {
        let mut items = vec![self.parse_pipe()?];
        while matches!(self.peek(), Some(Token::AndAnd)) {
            self.pos += 1;
            self.skip_newlines();
            items.push(self.parse_pipe()?);
        }
        if items.len() == 1 {
            Ok(items.into_iter().next().unwrap())
        } else {
            Ok(ShellExpr::And(items))
        }
    }

    fn parse_pipe(&mut self) -> Result<ShellExpr, String> {
        let mut items = vec![self.parse_atom()?];
        while matches!(self.peek(), Some(Token::Pipe)) {
            self.pos += 1;
            self.skip_newlines();
            items.push(self.parse_atom()?);
        }
        if items.len() == 1 {
            Ok(items.into_iter().next().unwrap())
        } else {
            Ok(ShellExpr::Pipe(items))
        }
    }

    fn parse_atom(&mut self) -> Result<ShellExpr, String> {
        if matches!(self.peek(), Some(Token::LParen)) {
            self.pos += 1;
            self.skip_newlines();
            let inner = self.parse_seq()?;
            self.skip_newlines();
            if !matches!(self.next(), Some(Token::RParen)) {
                return Err("Expected closing ')'".to_string());
            }
            return Ok(inner);
        }

        let mut words = Vec::new();
        while let Some(Token::Word(w)) = self.peek() {
            words.push(w.clone());
            self.pos += 1;
        }
        if words.is_empty() {
            return Err("Expected command".to_string());
        }

        let opts = ParseOptions {
            allow_exec_and_forget: self.allow_exec_and_forget,
            allow_eval: self.allow_eval,
            in_config: true,
        };
        let cmd = parse_cmd_args(&words, opts).map_err(|e| match e {
            ParseCmdError::Help(h) => format!("Help flag is not allowed in config: {h}"),
            ParseCmdError::Err(msg) => msg,
        })?;
        Ok(ShellExpr::Command(cmd))
    }
}
