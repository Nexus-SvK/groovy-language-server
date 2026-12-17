//! The fork's `BufferedTokenStream` and `CommonTokenStream` (default channel) over Groovy's
//! lexer. Tokens are fetched lazily, so a lexer error surfaces from whichever stream call first
//! needs the token after it, as in Java.

use crate::interval::EOF;
use crate::lexer::{DEFAULT_CHANNEL, LexError, Lexer, Token};

pub struct TokenStream<'g> {
    pub lexer: Lexer<'g>,
    pub tokens: Vec<Token>,
    p: isize,
    fetched_eof: bool,
}

pub type Result<T> = std::result::Result<T, LexError>;

impl<'g> TokenStream<'g> {
    pub fn new(lexer: Lexer<'g>) -> Self {
        TokenStream {
            lexer,
            tokens: Vec::new(),
            p: -1,
            fetched_eof: false,
        }
    }

    pub fn index(&self) -> isize {
        self.p
    }

    pub fn size(&self) -> usize {
        self.tokens.len()
    }

    pub fn get(&self, i: usize) -> &Token {
        &self.tokens[i]
    }

    fn sync(&mut self, i: isize) -> Result<bool> {
        let n = i - self.tokens.len() as isize + 1;
        if n > 0 {
            let fetched = self.fetch(n as usize)?;
            return Ok(fetched >= n as usize);
        }
        Ok(true)
    }

    fn fetch(&mut self, n: usize) -> Result<usize> {
        if self.fetched_eof {
            return Ok(0);
        }
        for i in 0..n {
            let t = self.lexer.next_token()?;
            let eof = t.ty == EOF;
            self.tokens.push(t);
            if eof {
                self.fetched_eof = true;
                return Ok(i + 1);
            }
        }
        Ok(n)
    }

    fn lazy_init(&mut self) -> Result<()> {
        if self.p == -1 {
            self.sync(0)?;
            self.p = self.adjust_seek_index(0)?;
        }
        Ok(())
    }

    fn adjust_seek_index(&mut self, i: isize) -> Result<isize> {
        self.next_token_on_channel(i, DEFAULT_CHANNEL)
    }

    fn next_token_on_channel(&mut self, mut i: isize, channel: i32) -> Result<isize> {
        self.sync(i)?;
        if i >= self.tokens.len() as isize {
            return Ok(self.tokens.len() as isize - 1);
        }
        let mut token = &self.tokens[i as usize];
        while token.channel != channel {
            if token.ty == EOF {
                return Ok(i);
            }
            i += 1;
            self.sync(i)?;
            token = &self.tokens[i as usize];
        }
        Ok(i)
    }

    fn previous_token_on_channel(&mut self, mut i: isize, channel: i32) -> Result<isize> {
        self.sync(i)?;
        if i >= self.tokens.len() as isize {
            return Ok(self.tokens.len() as isize - 1);
        }
        while i >= 0 {
            let token = &self.tokens[i as usize];
            if token.ty == EOF || token.channel == channel {
                return Ok(i);
            }
            i -= 1;
        }
        Ok(i)
    }

    pub fn seek(&mut self, index: isize) -> Result<()> {
        self.lazy_init()?;
        self.p = self.adjust_seek_index(index)?;
        Ok(())
    }

    /// `BufferedTokenStream.consume`.
    pub fn consume(&mut self) -> Result<()> {
        let skip_eof_check = if self.p >= 0 {
            if self.fetched_eof {
                self.p < self.tokens.len() as isize - 1
            } else {
                self.p < self.tokens.len() as isize
            }
        } else {
            false
        };
        if !skip_eof_check && self.la(1)? == EOF {
            return Err(LexError::Other(
                "IllegalStateException: cannot consume EOF".to_owned(),
            ));
        }
        if self.sync(self.p + 1)? {
            self.p = self.adjust_seek_index(self.p + 1)?;
        }
        Ok(())
    }

    /// `CommonTokenStream.LT(k)` for k >= 1: the index of the token.
    pub fn lt(&mut self, k: i32) -> Result<usize> {
        self.lazy_init()?;
        let mut i = self.p;
        let mut n = 1;
        while n < k {
            if self.sync(i + 1)? {
                i = self.next_token_on_channel(i + 1, DEFAULT_CHANNEL)?;
            }
            n += 1;
        }
        Ok(i.max(0) as usize)
    }

    /// `CommonTokenStream.LB(k)`: the index of the k-th on-channel token before the current one.
    pub fn lb(&mut self, k: i32) -> Result<Option<usize>> {
        self.lazy_init()?;
        if k == 0 || self.p - k as isize <= -1 {
            return Ok(None);
        }
        let mut i = self.p;
        let mut n = 1;
        while n <= k && i > 0 {
            i = self.previous_token_on_channel(i - 1, DEFAULT_CHANNEL)?;
            n += 1;
        }
        Ok(if i < 0 { None } else { Some(i as usize) })
    }

    pub fn la(&mut self, k: i32) -> Result<i32> {
        let i = self.lt(k)?;
        Ok(self.tokens[i].ty)
    }
}
