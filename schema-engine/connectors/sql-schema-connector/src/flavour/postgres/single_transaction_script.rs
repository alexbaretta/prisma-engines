//! Prepares PostgreSQL migration scripts to run inside one outer transaction
//! (`migrate deploy --single-transaction`, Prisma Lossless fork).
//!
//! The scan is lexical and fails closed: a script is either reduced to the list
//! of statements to execute, or refused with the statement and the reason.
//! An exact top-level `BEGIN` and the next exact `COMMIT` (the wrapper Prisma
//! generates around enum alterations, or a whole-file wrapper) are dropped,
//! because the outer transaction replaces them. Any other transaction control,
//! and any statement PostgreSQL cannot run inside a transaction block, is
//! refused.

use std::fmt;

/// A statement to execute, in script order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreparedStatement<'a> {
    /// 1-based position among the script's non-empty statements.
    pub(crate) number: usize,
    /// The statement text, trimmed, without the terminating semicolon.
    pub(crate) text: &'a str,
}

impl PreparedStatement<'_> {
    /// The first line of the statement, shortened, for error messages.
    pub(crate) fn excerpt(&self) -> String {
        excerpt(self.text)
    }
}

/// Why a script cannot run inside one outer transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptRefusal {
    /// 1-based position of the offending statement, or of the statement where
    /// an unterminated quote or comment starts.
    pub(crate) statement_number: usize,
    /// The first line of the offending statement, shortened.
    pub(crate) statement_excerpt: String,
    pub(crate) reason: RefusalReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefusalReason {
    /// Transaction control other than an exact `BEGIN` ... `COMMIT` wrapper.
    TransactionControl,
    /// A `BEGIN` while a wrapper is already open.
    NestedBegin,
    /// A `BEGIN` without a matching `COMMIT`.
    UnmatchedBegin,
    /// A `COMMIT` without an open wrapper.
    StrayCommit,
    /// A statement PostgreSQL cannot run inside a transaction block.
    NotAllowedInTransaction,
    /// A SQL-standard function body (`BEGIN ATOMIC`), which a lexical
    /// splitter cannot delimit.
    StandardFunctionBody,
    /// A quoted string, quoted identifier, dollar-quoted string or block
    /// comment that never ends.
    Unterminated,
}

impl fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RefusalReason::TransactionControl => {
                "it controls the transaction; only an exact `BEGIN` ... `COMMIT` wrapper is supported"
            }
            RefusalReason::NestedBegin => "it is a `BEGIN` nested inside another `BEGIN` ... `COMMIT` wrapper",
            RefusalReason::UnmatchedBegin => "it is a `BEGIN` without a matching `COMMIT`",
            RefusalReason::StrayCommit => "it is a `COMMIT` without a matching `BEGIN`",
            RefusalReason::NotAllowedInTransaction => "PostgreSQL cannot run it inside a transaction block",
            RefusalReason::StandardFunctionBody => {
                "SQL-standard function bodies (`BEGIN ATOMIC`) are not supported; use a dollar-quoted body"
            }
            RefusalReason::Unterminated => "a quoted string, quoted identifier or comment is not terminated",
        })
    }
}

/// Splits `script` into the statements to run inside one outer transaction, or
/// refuses it. See the module documentation.
pub(crate) fn prepare_single_transaction_script(script: &str) -> Result<Vec<PreparedStatement<'_>>, ScriptRefusal> {
    let mut prepared = Vec::new();
    let mut open_wrapper: Option<RawStatement<'_>> = None;

    for statement in lex_statements(script)? {
        match classify(&statement.words) {
            Class::Begin => {
                if open_wrapper.is_some() {
                    return Err(statement.refuse(RefusalReason::NestedBegin));
                }
                open_wrapper = Some(statement);
            }
            Class::Commit => {
                if open_wrapper.take().is_none() {
                    return Err(statement.refuse(RefusalReason::StrayCommit));
                }
            }
            Class::Refused(reason) => return Err(statement.refuse(reason)),
            Class::Allowed => prepared.push(PreparedStatement {
                number: statement.number,
                text: statement.text,
            }),
        }
    }

    match open_wrapper {
        Some(begin) => Err(begin.refuse(RefusalReason::UnmatchedBegin)),
        None => Ok(prepared),
    }
}

/// A non-empty statement with its top-level words (outside quotes and
/// comments), uppercased.
struct RawStatement<'a> {
    number: usize,
    text: &'a str,
    words: Vec<String>,
}

impl RawStatement<'_> {
    fn refuse(&self, reason: RefusalReason) -> ScriptRefusal {
        ScriptRefusal {
            statement_number: self.number,
            statement_excerpt: excerpt(self.text),
            reason,
        }
    }
}

const EXCERPT_MAX_CHARS: usize = 80;

fn excerpt(text: &str) -> String {
    let first_line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    if first_line.chars().count() <= EXCERPT_MAX_CHARS {
        first_line.to_owned()
    } else {
        let shortened: String = first_line.chars().take(EXCERPT_MAX_CHARS).collect();
        format!("{shortened}...")
    }
}

fn is_word_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_word_continue(byte: u8) -> bool {
    is_word_start(byte) || byte.is_ascii_digit() || byte == b'$'
}

/// Splits the script on top-level semicolons, skipping comments and quoted
/// text. Statements without any word (empty or comment-only) are dropped.
fn lex_statements(script: &str) -> Result<Vec<RawStatement<'_>>, ScriptRefusal> {
    let bytes = script.as_bytes();
    let mut statements = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut statement_start = 0;
    let mut i = 0;

    // Refuses at the statement being lexed: the next statement number.
    let unterminated = |statements: &Vec<RawStatement<'_>>, start: usize| ScriptRefusal {
        statement_number: statements.len() + 1,
        statement_excerpt: excerpt(&script[start..]),
        reason: RefusalReason::Unterminated,
    };

    while i < bytes.len() {
        let byte = bytes[i];
        match byte {
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i = script[i..].find('\n').map_or(bytes.len(), |offset| i + offset + 1);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while depth > 0 {
                    match (bytes.get(i), bytes.get(i + 1)) {
                        (None, _) => return Err(unterminated(&statements, statement_start)),
                        (Some(b'/'), Some(b'*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some(b'*'), Some(b'/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
            }
            b'\'' => {
                // An `E` or `e` prefix immediately before the quote makes an
                // escape string, where a backslash escapes the next byte.
                let escape_string =
                    i > 0 && matches!(bytes[i - 1], b'E' | b'e') && (i == 1 || !is_word_continue(bytes[i - 2]));
                i = skip_quoted(bytes, i + 1, b'\'', escape_string)
                    .ok_or_else(|| unterminated(&statements, statement_start))?;
            }
            b'"' => {
                i = skip_quoted(bytes, i + 1, b'"', false).ok_or_else(|| unterminated(&statements, statement_start))?;
            }
            b'$' => match dollar_quote_tag(bytes, i) {
                Some(tag_end) => {
                    let tag = &script[i..tag_end];
                    i = script[tag_end..]
                        .find(tag)
                        .map(|offset| tag_end + offset + tag.len())
                        .ok_or_else(|| unterminated(&statements, statement_start))?;
                }
                None => i += 1,
            },
            b';' => {
                push_statement(&mut statements, &script[statement_start..i], std::mem::take(&mut words));
                i += 1;
                statement_start = i;
            }
            _ if is_word_start(byte) && (i == 0 || !is_word_continue(bytes[i - 1])) => {
                let start = i;
                while i < bytes.len() && is_word_continue(bytes[i]) {
                    i += 1;
                }
                words.push(script[start..i].to_ascii_uppercase());
            }
            _ => i += 1,
        }
    }

    push_statement(&mut statements, &script[statement_start..], words);
    Ok(statements)
}

fn push_statement<'a>(statements: &mut Vec<RawStatement<'a>>, text: &'a str, words: Vec<String>) {
    if words.is_empty() {
        return;
    }
    statements.push(RawStatement {
        number: statements.len() + 1,
        text: text.trim(),
        words,
    });
}

/// Returns the index just past the closing quote, or `None` if the quoted text
/// does not end. A doubled quote character is an escaped quote.
fn skip_quoted(bytes: &[u8], mut i: usize, quote: u8, backslash_escapes: bool) -> Option<usize> {
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if backslash_escapes => i += 2,
            b if b == quote => {
                if bytes.get(i + 1) == Some(&quote) {
                    i += 2;
                } else {
                    return Some(i + 1);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// If a dollar-quote opening tag (`$$` or `$tag$`) starts at `i`, returns the
/// index just past it. `$1` (a parameter) and `$` inside identifiers are not
/// dollar quotes.
fn dollar_quote_tag(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_word_continue(bytes[i - 1]) {
        return None;
    }
    let mut j = i + 1;
    if bytes.get(j).is_some_and(|&b| is_word_start(b)) {
        while bytes.get(j).is_some_and(|&b| is_word_continue(b) && b != b'$') {
            j += 1;
        }
    }
    (bytes.get(j) == Some(&b'$')).then_some(j + 1)
}

enum Class {
    Begin,
    Commit,
    Allowed,
    Refused(RefusalReason),
}

fn classify(words: &[String]) -> Class {
    let word = |n: usize| words.get(n).map(String::as_str);
    let contains = |needle: &str| words.iter().any(|w| w == needle);
    use RefusalReason::*;

    match (word(0), word(1)) {
        (Some("BEGIN"), None) => Class::Begin,
        (Some("COMMIT"), None) => Class::Commit,
        (Some("BEGIN" | "COMMIT" | "END" | "ABORT"), _) => Class::Refused(TransactionControl),
        (Some("START"), Some("TRANSACTION")) => Class::Refused(TransactionControl),
        (Some("PREPARE"), Some("TRANSACTION")) => Class::Refused(TransactionControl),
        (Some("ROLLBACK"), _) => {
            let to_savepoint = match word(1) {
                Some("TO") => true,
                Some("WORK" | "TRANSACTION") => word(2) == Some("TO"),
                _ => false,
            };
            if to_savepoint {
                Class::Allowed
            } else {
                Class::Refused(TransactionControl)
            }
        }
        (Some("VACUUM"), _) => Class::Refused(NotAllowedInTransaction),
        (Some("CREATE" | "DROP"), Some("DATABASE" | "TABLESPACE" | "SUBSCRIPTION")) => {
            Class::Refused(NotAllowedInTransaction)
        }
        (Some("ALTER"), Some("SYSTEM" | "SUBSCRIPTION")) => Class::Refused(NotAllowedInTransaction),
        (Some("DISCARD"), Some("ALL")) => Class::Refused(NotAllowedInTransaction),
        (Some("CLUSTER"), None | Some("VERBOSE")) if words.len() <= 2 => Class::Refused(NotAllowedInTransaction),
        (Some("REINDEX"), second) => {
            if contains("CONCURRENTLY") || matches!(second, Some("DATABASE" | "SYSTEM")) {
                Class::Refused(NotAllowedInTransaction)
            } else {
                Class::Allowed
            }
        }
        (Some("CREATE"), _) if words.iter().take(3).any(|w| w == "INDEX") && contains("CONCURRENTLY") => {
            Class::Refused(NotAllowedInTransaction)
        }
        (Some("DROP"), Some("INDEX")) if word(2) == Some("CONCURRENTLY") => Class::Refused(NotAllowedInTransaction),
        (Some("CREATE"), _)
            if (contains("FUNCTION") || contains("PROCEDURE"))
                && words.windows(2).any(|pair| pair[0] == "BEGIN" && pair[1] == "ATOMIC") =>
        {
            Class::Refused(StandardFunctionBody)
        }
        _ => Class::Allowed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RefusalReason::*;

    fn texts(script: &str) -> Vec<&str> {
        prepare_single_transaction_script(script)
            .unwrap()
            .into_iter()
            .map(|statement| statement.text)
            .collect()
    }

    fn refusal(script: &str) -> (usize, RefusalReason) {
        let refusal = prepare_single_transaction_script(script).unwrap_err();
        (refusal.statement_number, refusal.reason)
    }

    #[test]
    fn splits_plain_statements_and_drops_empty_ones() {
        let script = "CREATE TABLE a (id INT);\n-- just a comment\n;\nCREATE TABLE b (id INT)\n";
        assert_eq!(texts(script), ["CREATE TABLE a (id INT)", "CREATE TABLE b (id INT)"]);
    }

    #[test]
    fn numbers_statements_among_non_empty_ones() {
        let statements = prepare_single_transaction_script("/* c */; SELECT 1; ; SELECT 2;").unwrap();
        assert_eq!(
            statements,
            [
                PreparedStatement {
                    number: 1,
                    text: "SELECT 1"
                },
                PreparedStatement {
                    number: 2,
                    text: "SELECT 2"
                },
            ]
        );
    }

    #[test]
    fn drops_the_generated_enum_wrapper() {
        // As rendered by `render_postgres_alter_enum`.
        let script = indoc::indoc! {r#"
            -- AlterEnum
            BEGIN;
            CREATE TYPE "Role_new" AS ENUM ('USER', 'ADMIN');
            ALTER TABLE "User" ALTER COLUMN "role" TYPE "Role_new" USING ("role"::text::"Role_new");
            ALTER TYPE "Role" RENAME TO "Role_old";
            ALTER TYPE "Role_new" RENAME TO "Role";
            DROP TYPE "public"."Role_old";
            COMMIT;

            -- CreateTable
            CREATE TABLE "Post" ("id" SERIAL NOT NULL);
        "#};
        assert_eq!(
            texts(script),
            [
                r#"CREATE TYPE "Role_new" AS ENUM ('USER', 'ADMIN')"#,
                r#"ALTER TABLE "User" ALTER COLUMN "role" TYPE "Role_new" USING ("role"::text::"Role_new")"#,
                r#"ALTER TYPE "Role" RENAME TO "Role_old""#,
                r#"ALTER TYPE "Role_new" RENAME TO "Role""#,
                r#"DROP TYPE "public"."Role_old""#,
                // Comments before a statement stay part of its text.
                "-- CreateTable\nCREATE TABLE \"Post\" (\"id\" SERIAL NOT NULL)",
            ]
        );
    }

    #[test]
    fn drops_a_whole_file_wrapper_and_several_blocks() {
        assert_eq!(texts("begin; SELECT 1; commit;"), ["SELECT 1"]);
        assert_eq!(
            texts("BEGIN; SELECT 1; COMMIT; SELECT 2; Begin; SELECT 3; Commit;"),
            ["SELECT 1", "SELECT 2", "SELECT 3"]
        );
    }

    #[test]
    fn refuses_unbalanced_wrappers() {
        assert_eq!(refusal("SELECT 1; COMMIT;"), (2, StrayCommit));
        assert_eq!(refusal("BEGIN; SELECT 1;"), (1, UnmatchedBegin));
        assert_eq!(refusal("BEGIN; BEGIN; SELECT 1; COMMIT; COMMIT;"), (2, NestedBegin));
    }

    #[test]
    fn refuses_other_transaction_control() {
        for statement in [
            "BEGIN ISOLATION LEVEL SERIALIZABLE",
            "BEGIN WORK",
            "BEGIN TRANSACTION",
            "COMMIT AND CHAIN",
            "COMMIT WORK",
            "START TRANSACTION",
            "END",
            "END TRANSACTION",
            "ABORT",
            "ROLLBACK",
            "ROLLBACK WORK",
            "PREPARE TRANSACTION 'x'",
            "COMMIT PREPARED 'x'",
            "ROLLBACK PREPARED 'x'",
        ] {
            assert_eq!(
                refusal(&format!("SELECT 1; {statement};")),
                (2, TransactionControl),
                "{statement}"
            );
        }
    }

    #[test]
    fn allows_savepoints_inside_and_outside_a_wrapper() {
        let script = "BEGIN; SAVEPOINT s; SELECT 1; ROLLBACK TO SAVEPOINT s; RELEASE SAVEPOINT s; COMMIT; \
                      SAVEPOINT t; ROLLBACK WORK TO t; ROLLBACK TRANSACTION TO t; RELEASE t;";
        assert_eq!(
            texts(script),
            [
                "SAVEPOINT s",
                "SELECT 1",
                "ROLLBACK TO SAVEPOINT s",
                "RELEASE SAVEPOINT s",
                "SAVEPOINT t",
                "ROLLBACK WORK TO t",
                "ROLLBACK TRANSACTION TO t",
                "RELEASE t",
            ]
        );
    }

    #[test]
    fn allows_prepared_statements_that_are_not_transactions() {
        assert_eq!(
            texts("PREPARE q (int) AS SELECT $1; EXECUTE q(1);"),
            ["PREPARE q (int) AS SELECT $1", "EXECUTE q(1)"]
        );
    }

    #[test]
    fn refuses_statements_postgres_cannot_run_in_a_transaction_block() {
        for statement in [
            r#"CREATE INDEX CONCURRENTLY "i" ON "t" ("c")"#,
            r#"CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS "i" ON "t" ("c")"#,
            r#"DROP INDEX CONCURRENTLY "i""#,
            r#"REINDEX INDEX CONCURRENTLY "i""#,
            r#"REINDEX (CONCURRENTLY) TABLE "t""#,
            "REINDEX DATABASE db",
            "REINDEX SYSTEM db",
            "VACUUM",
            r#"VACUUM ANALYZE "t""#,
            "CREATE DATABASE db",
            "DROP DATABASE db",
            "CREATE TABLESPACE ts LOCATION '/x'",
            "DROP TABLESPACE ts",
            "ALTER SYSTEM SET work_mem = '64MB'",
            "CLUSTER",
            "CLUSTER VERBOSE",
            "DISCARD ALL",
            "CREATE SUBSCRIPTION s CONNECTION 'x' PUBLICATION p",
            "ALTER SUBSCRIPTION s REFRESH PUBLICATION",
            "DROP SUBSCRIPTION s",
        ] {
            assert_eq!(
                refusal(&format!("SELECT 1;\n{statement};")),
                (2, NotAllowedInTransaction),
                "{statement}"
            );
        }
    }

    #[test]
    fn allows_the_transactional_forms_of_those_commands() {
        let script = r#"CREATE INDEX "i" ON "t" ("c"); DROP INDEX "i"; REINDEX TABLE "t"; CLUSTER "t" USING "i";
                        ALTER DATABASE db SET work_mem = '64MB'; DISCARD PLANS; CREATE TABLE "concurrently" (id INT);"#;
        assert_eq!(texts(script).len(), 7);
    }

    #[test]
    fn refuses_sql_standard_function_bodies() {
        let script = "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END;";
        assert_eq!(refusal(script), (1, StandardFunctionBody));
        let script = "CREATE OR REPLACE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC INSERT INTO t VALUES (1); END;";
        assert_eq!(refusal(script), (1, StandardFunctionBody));
    }

    #[test]
    fn ignores_keywords_and_semicolons_in_dollar_quoted_bodies() {
        let script = indoc::indoc! {r#"
            CREATE FUNCTION f() RETURNS trigger AS $body$
            BEGIN
              COMMIT; -- not ours
              RETURN NEW;
            END;
            $body$ LANGUAGE plpgsql;
            DO $$ BEGIN ROLLBACK; END $$;
        "#};
        let statements = texts(script);
        assert_eq!(statements.len(), 2);
        assert!(statements[0].starts_with("CREATE FUNCTION f()"));
        assert!(statements[0].ends_with("$body$ LANGUAGE plpgsql"));
        assert_eq!(statements[1], "DO $$ BEGIN ROLLBACK; END $$");
    }

    #[test]
    fn ignores_keywords_and_semicolons_in_strings_identifiers_and_comments() {
        let script = r#"INSERT INTO "commit;" VALUES ('COMMIT; it''s', E'\'; END;', U&'x;');
                        /* BEGIN; /* nested; */ COMMIT; */
                        -- ROLLBACK;
                        SELECT "a""b;""" FROM t;"#;
        assert_eq!(
            texts(script),
            [
                r#"INSERT INTO "commit;" VALUES ('COMMIT; it''s', E'\'; END;', U&'x;')"#,
                "/* BEGIN; /* nested; */ COMMIT; */\n                        -- ROLLBACK;\n                        SELECT \"a\"\"b;\"\"\" FROM t",
            ]
        );
    }

    #[test]
    fn a_backslash_does_not_escape_in_standard_strings() {
        // standard_conforming_strings: 'a\' is the string `a\`.
        assert_eq!(texts(r"SELECT 'a\'; SELECT 2;"), [r"SELECT 'a\'", "SELECT 2"]);
    }

    #[test]
    fn parameters_and_identifiers_with_dollars_are_not_dollar_quotes() {
        assert_eq!(
            texts("SELECT $1, a$b FROM t; SELECT 2;"),
            ["SELECT $1, a$b FROM t", "SELECT 2"]
        );
    }

    #[test]
    fn fails_closed_on_unterminated_text() {
        assert_eq!(refusal("SELECT 1; SELECT 'abc;"), (2, Unterminated));
        assert_eq!(refusal("SELECT 1; SELECT \"abc;"), (2, Unterminated));
        assert_eq!(refusal("SELECT 1; SELECT $x$ abc;"), (2, Unterminated));
        assert_eq!(refusal("SELECT 1; /* a /* b */ ;"), (2, Unterminated));
        assert_eq!(refusal("SELECT E'abc\\';"), (1, Unterminated));
    }

    #[test]
    fn refusals_carry_a_shortened_first_line() {
        let long_name = "x".repeat(100);
        let refusal =
            prepare_single_transaction_script(&format!("SELECT 1;\n\n  VACUUM {long_name}\n  ANALYZE;")).unwrap_err();
        assert_eq!(refusal.statement_number, 2);
        assert_eq!(refusal.statement_excerpt, format!("VACUUM {}...", "x".repeat(73)));
        assert_eq!(
            refusal.reason.to_string(),
            "PostgreSQL cannot run it inside a transaction block"
        );
    }

    #[test]
    fn non_ascii_text_is_handled() {
        assert_eq!(
            texts("INSERT INTO t VALUES ('é;ü'); SELECT 'ok';"),
            ["INSERT INTO t VALUES ('é;ü')", "SELECT 'ok'"]
        );
    }
}
