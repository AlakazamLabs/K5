//! `POST /cli/db/query`'s body: at most [`DB_QUERY_MAX_BODY`] bytes, the
//! statement and its values with it. A longer one is answered 413 unread.
//! `POST /cli/db/sql` has its own limit ([`super::query_door`]).

use tokio::io::AsyncRead;

use crate::cli_response::CliResponse;
use crate::routes::http::BodyTooLarge;
use crate::sql::routes::DB_QUERY_MAX_BODY;

/// The body, or the refusal of one that is too long.
pub(crate) async fn read<R: AsyncRead + Unpin>(stream: &mut R, buf: &mut [u8], max: usize) -> Result<Vec<u8>, BodyTooLarge> {
    crate::routes::http::read_post_body_capped(stream, buf, max).await
}

/// [`read`], with a refusal answered on `stream` (413, then what the client
/// still sends is drained); the caller closes the connection.
pub(crate) async fn read_or_answer(stream: &mut tokio::net::TcpStream, buf: &mut [u8]) -> Option<Vec<u8>> {
    read_up_to(stream, buf, DB_QUERY_MAX_BODY).await
}

pub(crate) async fn read_up_to(stream: &mut tokio::net::TcpStream, buf: &mut [u8], max: usize) -> Option<Vec<u8>> {
    match read(stream, buf, max).await {
        Ok(b) => Some(b),
        Err(refused) => {
            let r = too_large(max);
            crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
            None
        }
    }
}

pub(crate) fn too_large(max: usize) -> CliResponse {
    CliResponse {
        status: "413 Payload Too Large",
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": "too_large", "hint": format!("a query's request carries at most {} KiB", max / 1024) } }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncWriteExt;

    use super::*;

    async fn send(body_len: usize) -> Result<usize, String> {
        let (mut client, mut server) = tokio::io::duplex(64 * 1024);
        let writer = tokio::spawn(async move {
            let head = format!("POST /cli/db/query HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {body_len}\r\n\r\n");
            client.write_all(head.as_bytes()).await.expect("head");
            // The reader may stop early: what isn't taken is not an error here.
            let _ = client.write_all(&vec![b' '; body_len]).await;
        });
        let mut buf = vec![0u8; 16 * 1024];
        let r = read(&mut server, &mut buf, DB_QUERY_MAX_BODY).await.map(|b| b.len()).map_err(|_| {
            let r = too_large(DB_QUERY_MAX_BODY);
            format!("{} {}", r.status, r.body)
        });
        drop(server);
        let _ = writer.await;
        r
    }

    #[tokio::test]
    async fn a_query_s_body_is_a_mebibyte_at_most() {
        assert_eq!(DB_QUERY_MAX_BODY, 1 << 20);
        assert_eq!(send(900 * 1024).await, Ok(900 * 1024), "more than psql could take as an argument");
        assert_eq!(send(DB_QUERY_MAX_BODY).await, Ok(DB_QUERY_MAX_BODY));
        let over = send(DB_QUERY_MAX_BODY + 1).await;
        assert!(over.as_ref().is_err_and(|e| e.starts_with("413") && e.contains("too_large") && e.contains("1024 KiB")), "{over:?}");
    }
}
