// SPDX-License-Identifier: Apache-2.0
//! Bounded newline-delimited JSON framing; no unbounded read_line allocations.
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use waffle_core::{ErrorCode, Result, WaffleError};

/// Read one newline-terminated frame within a byte budget, excluding its newline.
pub async fn read_frame<R: AsyncBufRead + Unpin>(reader: &mut R, max: usize) -> Result<Vec<u8>> {
    let mut frame = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|_| io_error())?;
        if available.is_empty() {
            return Err(WaffleError::new(
                ErrorCode::MalformedRequest,
                "The message ended before its newline.",
            ));
        }
        let end = available.iter().position(|b| *b == b'\n').map(|i| i + 1);
        let count = end.unwrap_or(available.len());
        if frame.len() + count > max {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "The message exceeds the protocol size limit.",
            ));
        }
        frame.extend_from_slice(&available[..count]);
        reader.consume(count);
        if end.is_some() {
            frame.pop();
            return Ok(frame);
        }
    }
}

/// Encode a bounded JSON frame and flush it. Callers impose an overall timeout.
pub async fn write_frame<W: AsyncWrite + Unpin, T: serde::Serialize>(
    writer: &mut W,
    value: &T,
    max: usize,
) -> Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| io_error())?;
    bytes.push(b'\n');
    if bytes.len() > max {
        return Err(WaffleError::new(
            ErrorCode::InvalidInput,
            "The response exceeds the protocol size limit.",
        ));
    }
    writer.write_all(&bytes).await.map_err(|_| io_error())?;
    writer.flush().await.map_err(|_| io_error())
}

fn io_error() -> WaffleError {
    WaffleError::new(ErrorCode::Io, "Local message transport failed.")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn bounded_frames_and_missing_newline() -> Result<()> {
        assert_eq!(read_frame(&mut &b"abc\nrest"[..], 4).await?, b"abc");
        assert!(read_frame(&mut &b"abc\n"[..], 3).await.is_err());
        assert!(read_frame(&mut &b"abc"[..], 4).await.is_err());
        assert!(read_frame(&mut &b""[..], 4).await.is_err());
        Ok(())
    }
}
