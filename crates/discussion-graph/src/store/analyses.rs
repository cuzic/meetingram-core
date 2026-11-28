//! Saved TOC diagram analyses (ADR 0006 section 2). Bodies are stored only here
//! and never logged.

use std::str::FromStr;

use recorder_domain::SessionId;
use rusqlite::{params, types::Type, Row};

use super::{GraphStore, StoreError};
use crate::{AnalysisKind, CloudDiagram, EditRejection, ElementKey, ElementOp, UnknownValue};

/// A validated analysis to save. A later save with the same key replaces the row.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NewAnalysis<'a> {
    pub kind: AnalysisKind,
    pub subject: &'a str,
    /// The graph revision the input was built from.
    pub based_on_rev: u64,
    pub body_json: &'a str,
    pub provider_model: Option<&'a str>,
    pub dropped: usize,
    pub downgraded: usize,
}

impl<'a> NewAnalysis<'a> {
    pub fn new(
        kind: AnalysisKind,
        subject: &'a str,
        based_on_rev: u64,
        body_json: &'a str,
    ) -> Self {
        Self {
            kind,
            subject,
            based_on_rev,
            body_json,
            provider_model: None,
            dropped: 0,
            downgraded: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredAnalysis {
    pub kind: AnalysisKind,
    pub subject: String,
    pub based_on_rev: u64,
    pub body_json: String,
    pub provider_model: Option<String>,
    pub dropped: usize,
    pub downgraded: usize,
    pub created_at: String,
    /// Advances by one every time the row is written, by a save or an edit.
    /// A row deleted and saved again starts from 0, so compare it with
    /// `created_at`.
    pub revision: u64,
}

const COLUMNS: &str = "kind, subject, based_on_rev, body_json, provider_model, dropped, downgraded, created_at, revision";

fn read(row: &Row<'_>) -> rusqlite::Result<StoredAnalysis> {
    let kind: String = row.get(0)?;
    Ok(StoredAnalysis {
        kind: AnalysisKind::from_str(&kind).map_err(|error: UnknownValue| {
            rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error))
        })?,
        subject: row.get(1)?,
        based_on_rev: row.get(2)?,
        body_json: row.get(3)?,
        provider_model: row.get(4)?,
        dropped: row.get(5)?,
        downgraded: row.get(6)?,
        created_at: row.get(7)?,
        revision: row.get(8)?,
    })
}

impl GraphStore {
    /// Save the latest analysis for its key, replacing any earlier one.
    /// Call this inside the same `db()` section that checks the graph generation.
    pub fn save_analysis(
        &mut self,
        session_id: SessionId,
        analysis: &NewAnalysis<'_>,
    ) -> Result<(), StoreError> {
        let tx = self.begin_write()?;
        tx.execute(
            "INSERT INTO graph_analyses
                 (session_id, kind, subject, based_on_rev, body_json, provider_model, dropped, downgraded)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (session_id, kind, subject) DO UPDATE SET
                 based_on_rev = excluded.based_on_rev,
                 body_json = excluded.body_json,
                 provider_model = excluded.provider_model,
                 dropped = excluded.dropped,
                 downgraded = excluded.downgraded,
                 created_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                 revision = graph_analyses.revision + 1",
            params![
                session_id.to_string(),
                analysis.kind.as_str(),
                analysis.subject,
                analysis.based_on_rev,
                analysis.body_json,
                analysis.provider_model,
                analysis.dropped,
                analysis.downgraded
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn analysis(
        &self,
        session_id: SessionId,
        kind: AnalysisKind,
        subject: &str,
    ) -> Result<Option<StoredAnalysis>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM graph_analyses
                     WHERE session_id = ?1 AND kind = ?2 AND subject = ?3"
                ),
                params![session_id.to_string(), kind.as_str(), subject],
                read,
            )
            .optional()?)
    }

    /// All saved analyses of one kind for a session, ordered by subject.
    pub fn analyses(
        &self,
        session_id: SessionId,
        kind: AnalysisKind,
    ) -> Result<Vec<StoredAnalysis>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM graph_analyses
             WHERE session_id = ?1 AND kind = ?2 ORDER BY subject"
        ))?;
        let rows = stmt.query_map(params![session_id.to_string(), kind.as_str()], read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Delete one analysis and report whether a row existed.
    pub fn delete_analysis(
        &mut self,
        session_id: SessionId,
        kind: AnalysisKind,
        subject: &str,
    ) -> Result<bool, StoreError> {
        let tx = self.begin_write()?;
        let changed = tx.execute(
            "DELETE FROM graph_analyses WHERE session_id = ?1 AND kind = ?2 AND subject = ?3",
            params![session_id.to_string(), kind.as_str(), subject],
        )?;
        tx.commit()?;
        Ok(changed > 0)
    }
}

/// Why [`GraphStore::apply_analysis_edit`] did not write.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AnalysisEditError {
    /// The row was deleted. The screen should say the analysis is gone.
    #[error("the analysis no longer exists")]
    Missing,
    /// The row was replaced or edited since the screen read it. The screen
    /// should ask to reopen it.
    #[error("the analysis changed since it was read")]
    Stale,
    /// Only conflict clouds can be edited.
    #[error("this kind of analysis cannot be edited")]
    UnsupportedKind,
    /// The saved body is not a conflict cloud.
    #[error("the saved analysis body is not a conflict cloud")]
    InvalidBody,
    /// The utterance is not in the input of the analysis.
    #[error("the utterance is not in the input of the analysis")]
    UnknownUid,
    /// The analysis has no such element.
    #[error("the analysis has no such element")]
    UnknownKey,
    /// The operation does not apply to the element.
    #[error("the operation does not apply to the element")]
    NotApplicable,
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<EditRejection> for AnalysisEditError {
    fn from(rejection: EditRejection) -> Self {
        match rejection {
            EditRejection::UnknownKey => Self::UnknownKey,
            EditRejection::UnknownUid => Self::UnknownUid,
            EditRejection::NotApplicable => Self::NotApplicable,
        }
    }
}

impl From<rusqlite::Error> for AnalysisEditError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

impl GraphStore {
    /// Apply one operation to one element of a saved conflict cloud (ADR 0006
    /// section 8) and return the new `revision`.
    ///
    /// One `BEGIN IMMEDIATE` transaction reads the row, checks that its
    /// `(created_at, revision)` is the pair the caller read, applies the
    /// operation to the body read here, and writes it with `revision + 1`.
    /// Nothing is written on any error. Call it inside the same `db()` section
    /// as other writers. Log only [`ElementOp::kind`], never the body or a uid.
    #[allow(
        clippy::too_many_arguments,
        reason = "The row identity and the (created_at, revision) pair stay explicit"
    )]
    pub fn apply_analysis_edit(
        &mut self,
        session_id: SessionId,
        kind: AnalysisKind,
        subject: &str,
        created_at: &str,
        revision: u64,
        key: ElementKey,
        op: ElementOp<'_>,
    ) -> Result<u64, AnalysisEditError> {
        use rusqlite::OptionalExtension;
        let sid = session_id.to_string();
        let tx = self.begin_write()?;
        let found: Option<(String, String, u64)> = tx
            .query_row(
                "SELECT body_json, created_at, revision FROM graph_analyses
                 WHERE session_id = ?1 AND kind = ?2 AND subject = ?3",
                params![sid, kind.as_str(), subject],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((body, saved_at, saved_revision)) = found else {
            return Err(AnalysisEditError::Missing);
        };
        if saved_at != created_at || saved_revision != revision {
            return Err(AnalysisEditError::Stale);
        }
        if kind != AnalysisKind::Cloud {
            return Err(AnalysisEditError::UnsupportedKind);
        }
        let mut diagram: CloudDiagram =
            serde_json::from_str(&body).map_err(|_| AnalysisEditError::InvalidBody)?;
        diagram.apply_edit(key, op)?;
        let body = serde_json::to_string(&diagram).map_err(StoreError::from)?;
        let next = revision + 1;
        tx.execute(
            "UPDATE graph_analyses SET body_json = ?4, revision = ?5
             WHERE session_id = ?1 AND kind = ?2 AND subject = ?3",
            params![sid, kind.as_str(), subject, body, next],
        )?;
        tx.commit()?;
        Ok(next)
    }
}
