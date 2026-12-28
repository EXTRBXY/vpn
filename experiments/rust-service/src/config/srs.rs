//! Структурный инспектор SRS v1–4 (паритет с .NET). Не исполняет правила.
use super::ConfigError;
use flate2::read::ZlibDecoder;
use std::io::Read;

const LIMIT: usize = 128 * 1024 * 1024;
type Result<T> = std::result::Result<T, ConfigError>;
const INVALID: ConfigError = ConfigError::InvalidRuleSet;

pub(super) fn has_ip_conditions(bytes: &[u8]) -> Result<bool> {
    if bytes.len() < 4 || &bytes[..3] != b"SRS" || !(1..=4).contains(&bytes[3]) {
        return Err(INVALID);
    }
    Parser {
        stream: ZlibDecoder::new(&bytes[4..]),
        remaining: LIMIT,
    }
    .rules(0)
}

struct Parser<R> {
    stream: R,
    remaining: usize,
}
impl<R: Read> Parser<R> {
    fn byte(&mut self) -> Result<u8> {
        self.remaining = self.remaining.checked_sub(1).ok_or(INVALID)?;
        let mut b = [0];
        self.stream.read_exact(&mut b).map_err(|_| INVALID)?;
        Ok(b[0])
    }
    fn length(&mut self) -> Result<usize> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            if shift == 63 && b > 1 {
                return Err(INVALID);
            }
            n |= u64::from(b & 127) << shift;
            if b & 128 == 0 {
                return if n <= LIMIT as u64 {
                    Ok(n as usize)
                } else {
                    Err(INVALID)
                };
            }
        }
        Err(INVALID)
    }
    fn skip(&mut self, mut count: usize) -> Result<()> {
        self.remaining = self.remaining.checked_sub(count).ok_or(INVALID)?;
        let mut buffer = [0; 4096];
        while count > 0 {
            let n = count.min(buffer.len());
            self.stream
                .read_exact(&mut buffer[..n])
                .map_err(|_| INVALID)?;
            count -= n;
        }
        Ok(())
    }
    fn skip_block(&mut self, multiplier: usize) -> Result<()> {
        let n = self.length()?.checked_mul(multiplier).ok_or(INVALID)?;
        self.skip(n)
    }
    fn rules(&mut self, depth: usize) -> Result<bool> {
        if depth > 100 {
            return Err(INVALID);
        }
        for _ in 0..self.length()? {
            match self.byte()? {
                0 => {
                    if self.default_rule()? {
                        return Ok(true);
                    }
                }
                1 => {
                    if self.byte()? > 1 {
                        return Err(INVALID);
                    }
                    if self.rules(depth + 1)? {
                        return Ok(true);
                    }
                    self.byte()?;
                }
                _ => return Err(INVALID),
            }
        }
        Ok(false)
    }
    fn default_rule(&mut self) -> Result<bool> {
        loop {
            match self.byte()? {
                5 | 6 | 21 | 22 => return Ok(true),
                2 | 16 => {
                    self.byte()?;
                    self.skip_block(8)?;
                    self.skip_block(8)?;
                    self.skip_block(1)?;
                }
                0 | 7 | 9 => self.skip_block(2)?,
                18 => self.skip_block(1)?,
                19 | 20 => {}
                1 | 3 | 4 | 8 | 10 | 11 | 12 | 13 | 14 | 15 | 17 => {
                    for _ in 0..self.length()? {
                        self.skip_block(1)?;
                    }
                }
                255 => {
                    self.byte()?;
                    return Ok(false);
                }
                _ => return Err(INVALID),
            }
        }
    }
}
