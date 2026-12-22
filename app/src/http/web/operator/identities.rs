//! Credential metadata is visible only inside the authenticated workspace.
use super::*;

struct Identity {
    operator: String,
    name: String,
    cn: String,
    prefix: String,
    created: String,
    seen: Option<String>,
    revoked: Option<String>,
    members: i64,
}

impl Page<'_> {
    pub(in crate::http::web) fn identities(
        &self,
        db: &Connection,
        owner: &str,
        admin: bool,
    ) -> Api<String> {
        let groups = self.path == "/users";
        let scope = if admin { None } else { Some(owner) };
        let total: i64 = db.query_row(
            "SELECT count(*) FROM credentials WHERE ?1 IS NULL OR operator_id=?1",
            [scope],
            |r| r.get(0),
        )?;
        // Project only metadata and a short fingerprint. Never retrieve PEM.
        let mut stmt=db.prepare("SELECT c.operator_id,coalesce(o.name,c.operator_id),c.common_name,
            CASE WHEN length(c.fingerprint)=64 THEN substr(c.fingerprint,1,?2) ELSE '—' END,c.created_at,c.last_seen_at,c.revoked_at,
            count(*) OVER(PARTITION BY c.operator_id)
            FROM credentials c LEFT JOIN operators o ON c.operator_id=o.id
            WHERE ?1 IS NULL OR c.operator_id=?1
            ORDER BY CASE WHEN ?3 THEN c.operator_id END,c.created_at DESC,c.id
            LIMIT ?4 OFFSET ?5")?;
        let rows = stmt.query_map(
            params![
                scope,
                if groups { 16 } else { 24 },
                groups,
                SIZE + 1,
                (self.page - 1) * SIZE
            ],
            |r| {
                Ok(Identity {
                    operator: r.get(0)?,
                    name: r.get(1)?,
                    cn: r.get(2)?,
                    prefix: r.get(3)?,
                    created: r.get(4)?,
                    seen: r.get(5)?,
                    revoked: r.get(6)?,
                    members: r.get(7)?,
                })
            },
        )?;
        let mut out = format!(
            r#"<section class="sky-wrap sky-account"><div class="sky-toolbar"><h1>{}</h1><span>{} · {total}</span></div>
        <nav class="sky-switch"><a href="/keys">{}</a><a href="/users">{}</a><a href="/docs/api-keys">mTLS →</a></nav><div>"#,
            self.t(if groups {
                "identity.users"
            } else {
                "identity.keys"
            }),
            self.t("launch.total"),
            self.t("identity.keys"),
            self.t("identity.users")
        );
        let mut current = None;
        let mut count = 0;
        for row in rows {
            let row = row?;
            count += 1;
            if count > SIZE {
                break;
            }
            let operator = format!(
                "<bdi>{}</bdi> · <bdi>{}</bdi>",
                esc(&row.name),
                esc(&row.operator)
            );
            if groups && current.as_ref() != Some(&row.operator) {
                write!(out, "<h2>{operator} ({})</h2>", row.members).unwrap();
                current = Some(row.operator);
            }
            let status = match row.revoked {
                Some(date) => format!("{} · {}", self.t("identity.revoked"), esc(&date)),
                None => self.t("identity.open"),
            };
            write!(out,r#"<article class="sky-item"><div class="sky-item-title"><strong><bdi>{}</bdi></strong><small>{status}</small></div>"#,esc(&row.cn)).unwrap();
            if !groups {
                write!(out, "<p>{operator}</p>").unwrap()
            }
            let seen = row.seen.as_deref().map(esc).unwrap_or_else(|| "—".into());
            write!(out,r#"<dl><div><dt>SHA-256</dt><dd><code dir="ltr">{}…</code></dd></div>
                <div><dt>{}</dt><dd><bdi>{}</bdi></dd></div><div><dt>{}</dt><dd><bdi>{seen}</bdi></dd></div></dl></article>"#,
                esc(&row.prefix),self.t("identity.created"),esc(&row.created),self.t("identity.seen")).unwrap();
        }
        Ok(self.finish(out, count) + "</section>")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tenant_pagination() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE operators(id,name);
            INSERT INTO operators VALUES('a','Same'),('b','Same');
            CREATE TABLE credentials(id INTEGER PRIMARY KEY,operator_id,common_name,fingerprint,created_at,last_seen_at,revoked_at);
            WITH RECURSIVE seq(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM seq WHERE x<21)
            INSERT INTO credentials SELECT x,'a','<script>', '0123456789abcdef12345678secret'||hex(zeroblob(17)),'date',NULL,NULL FROM seq;
            INSERT INTO credentials VALUES(22,'b','private','abcdef','day',NULL,'<revoked>');PRAGMA query_only=ON;").unwrap();
        let args = Words::new();
        let mut p = Page::parse("/users", &args, "").unwrap();
        let first = p.identities(&db, "a", false).unwrap();
        assert_eq!(first.matches("<article").count(), 20);
        assert!(
            first.contains("(21)") && first.contains("page=2") && first.contains("&lt;script&gt;")
        );
        assert!(!first.contains("secret") && !first.contains("<script>"));
        p.page = 2;
        let own = p.identities(&db, "a", false).unwrap();
        assert_eq!(own.matches("<article").count(), 1);
        assert!(!own.contains("private"));
        let all = p.identities(&db, "a", true).unwrap();
        assert_eq!(all.matches("<h2>").count(), 2);
        assert!(all.contains("&lt;revoked&gt;") && all.contains("0123456789abcdef…"));
        p.path = "/keys";
        p.page = 1;
        assert!(
            p.identities(&db, "a", false)
                .unwrap()
                .contains("0123456789abcdef12345678…")
        );
        assert!(
            p.identities(&db, "absent", false)
                .unwrap()
                .contains(&p.t("ops.empty"))
        );
    }
}
