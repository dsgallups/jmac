//! The jobs journal in `state.sqlite` (ARCHITECTURE §1.4, §7.6, §8.1): every multi-step job is a
//! row of `jobs` (Core's `0001_core.sql`) plus one `job_steps` row per completed step.
//!
//! - A job's kind and state are stored as the model's JSON (`JobKind`, `JobState`), so the
//!   journal reads back exactly what was written.
//! - **Ids.** The row's id is the job's id everywhere (`JobId`): the core's `JobManager` takes it
//!   from [`crate::Store::journal_begin`], so a job keeps its id across a restart.
//! - **Liveness.** A running job holds `flock` on `locks/job-<id>.lock` ([`crate::Store::journal_begin`]);
//!   the kernel drops it when the process dies. [`crate::Store::recover_jobs`] turns every
//!   `queued`/`running` row whose lock is free into `interrupted` ("Resume" restarts after the
//!   last completed step). Two processes (the app and the CLI) share the file, so a row another
//!   live process is running is never touched.

use crate::db::StateDb;
use crate::error::{Result, StoreError};
use crate::fsutil;
use rusqlite::{OptionalExtension as _, params};
use wtm_model::{Bytes, JobId, JobKind, JobState};

/// One journal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRow {
    pub id: JobId,
    pub kind: JobKind,
    pub label: String,
    pub state: JobState,
    pub step: u16,
    pub steps: u16,
    pub estimate: Option<Bytes>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// The `state_tag` column for a state.
pub fn state_tag(s: &JobState) -> &'static str {
    match s {
        JobState::Queued => "queued",
        JobState::Running { .. } => "running",
        JobState::Succeeded => "succeeded",
        JobState::Failed { .. } => "failed",
        JobState::Cancelled => "cancelled",
        JobState::Interrupted { .. } => "interrupted",
    }
}

fn json<T: serde::Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| StoreError::invalid("journal JSON", e.to_string()))
}

impl StateDb {
    /// Inserts a `queued` job and returns its id.
    pub fn job_insert(
        &self,
        kind: &JobKind,
        label: &str,
        steps: u16,
        estimate: Option<Bytes>,
    ) -> Result<JobId> {
        let now = fsutil::unix_now();
        let tag = serde_json::to_value(kind.tag())
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| StoreError::invalid("job kind", "no tag"))?;
        self.conn.execute(
            "INSERT INTO jobs (kind_tag, kind, label, state_tag, state, step, steps, estimate_bytes, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'queued', ?4, 0, ?5, ?6, ?7, ?7)",
            params![
                tag,
                json(kind)?,
                label,
                json(&JobState::Queued)?,
                steps,
                estimate.map(|b| i64::try_from(b.0).unwrap_or(i64::MAX)),
                now
            ],
        )?;
        let id = u32::try_from(self.conn.last_insert_rowid())
            .map_err(|_| StoreError::invalid("job id", "out of range"))?;
        Ok(JobId(id))
    }

    /// Records a new state (and, for `Running`, the current step).
    pub fn job_set_state(&self, id: JobId, state: &JobState) -> Result<()> {
        let now = fsutil::unix_now();
        let n = match state {
            JobState::Running { step, of, .. } => self.conn.execute(
                "UPDATE jobs SET state_tag = ?2, state = ?3, step = min(?4, max(steps, ?5)),
                     steps = max(steps, ?5), updated_at = max(?6, created_at) WHERE id = ?1",
                params![id.0, state_tag(state), json(state)?, step, of, now],
            )?,
            _ => self.conn.execute(
                "UPDATE jobs SET state_tag = ?2, state = ?3, updated_at = max(?4, created_at)
                 WHERE id = ?1",
                params![id.0, state_tag(state), json(state)?, now],
            )?,
        };
        if n == 0 {
            return Err(StoreError::NotInstalled(format!("job {id}")));
        }
        Ok(())
    }

    /// Records a `Running` state only while the job is unfinished: step reports reach the journal
    /// on their own threads, so one may arrive after the job's final state.
    pub fn job_set_running(&self, id: JobId, state: &JobState) -> Result<()> {
        let now = fsutil::unix_now();
        let JobState::Running { step, of, .. } = state else {
            return Err(StoreError::invalid("job state", "not running"));
        };
        self.conn.execute(
            "UPDATE jobs SET state_tag = 'running', state = ?2, step = min(?3, max(steps, ?4)),
                 steps = max(steps, ?4), updated_at = max(?5, created_at)
             WHERE id = ?1 AND state_tag IN ('queued', 'running')",
            params![id.0, json(state)?, step, of, now],
        )?;
        Ok(())
    }

    /// Turns the job `interrupted` only if it is still `queued` or `running`: a job that another
    /// process finished meanwhile keeps its final state. `true` when the row changed.
    pub fn job_interrupt_unfinished(&self, id: JobId) -> Result<bool> {
        let now = fsutil::unix_now();
        let state = JobState::Interrupted { error: None };
        let n = self.conn.execute(
            "UPDATE jobs SET state_tag = ?2, state = ?3, updated_at = max(?4, created_at)
             WHERE id = ?1 AND state_tag IN ('queued', 'running')",
            params![id.0, state_tag(&state), json(&state)?, now],
        )?;
        Ok(n > 0)
    }

    /// Records that `step` (1-based) completed.
    pub fn job_step_done(&self, id: JobId, step: u16, label: &str) -> Result<()> {
        let now = fsutil::unix_now();
        self.conn.execute(
            "INSERT INTO job_steps (job_id, step, label, completed_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (job_id, step) DO UPDATE SET label = excluded.label,
                completed_at = excluded.completed_at",
            params![id.0, step, label, now],
        )?;
        self.conn.execute(
            "UPDATE jobs SET step = max(step, min(?2, steps)), updated_at = max(?3, created_at)
             WHERE id = ?1",
            params![id.0, step, now],
        )?;
        Ok(())
    }

    /// The steps completed so far, ascending.
    pub fn job_completed_steps(&self, id: JobId) -> Result<Vec<u16>> {
        let mut st = self
            .conn
            .prepare("SELECT step FROM job_steps WHERE job_id = ?1 ORDER BY step")?;
        Ok(st
            .query_map([id.0], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn job_get(&self, id: JobId) -> Result<Option<JournalRow>> {
        let raw = self
            .conn
            .query_row(
                "SELECT id, kind, label, state, step, steps, estimate_bytes, created_at, updated_at
                 FROM jobs WHERE id = ?1",
                [id.0],
                raw_row,
            )
            .optional()?;
        raw.map(parse_row).transpose()
    }

    /// Rows still `queued`, `running` or `interrupted`.
    pub fn jobs_unfinished(&self) -> Result<Vec<JournalRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, label, state, step, steps, estimate_bytes, created_at, updated_at
             FROM jobs WHERE state_tag IN ('queued', 'running', 'interrupted') ORDER BY id",
        )?;
        let raws = st
            .query_map([], raw_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        raws.into_iter().map(parse_row).collect()
    }
}

type RawRow = (u32, String, String, String, u16, u16, Option<i64>, i64, i64);

fn raw_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
    ))
}

fn parse_row(
    (id, kind, label, state, step, steps, estimate, created_at, updated_at): RawRow,
) -> Result<JournalRow> {
    let bad = |what: &str, e: serde_json::Error| {
        StoreError::corrupt("state.sqlite", format!("job {id}: {what}: {e}"))
    };
    Ok(JournalRow {
        id: JobId(id),
        kind: serde_json::from_str(&kind).map_err(|e| bad("kind", e))?,
        label,
        state: serde_json::from_str(&state).map_err(|e| bad("state", e))?,
        step,
        steps,
        estimate: estimate.map(|b| Bytes(u64::try_from(b).unwrap_or(0))),
        created_at,
        updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ArtifactId, CoreError, Count, Progress, ProgressUnit};

    fn kind() -> JobKind {
        JobKind::InstallArtifact(ArtifactId::new("runtime/sikarugir-11.0_1").unwrap())
    }

    #[test]
    fn a_job_round_trips_through_the_journal() {
        let db = StateDb::in_memory().unwrap();
        let id = db
            .job_insert(&kind(), "Install Sikarugir", 8, Some(Bytes(1_000)))
            .unwrap();
        let row = db.job_get(id).unwrap().unwrap();
        assert_eq!(row.kind, kind());
        assert_eq!(row.state, JobState::Queued);
        assert_eq!(
            (row.step, row.steps, row.estimate),
            (0, 8, Some(Bytes(1_000)))
        );
        let running = JobState::Running {
            step: 2,
            of: 8,
            progress: Progress {
                done: Count(5),
                total: Some(Count(10)),
                unit: ProgressUnit::Bytes,
                phase: "fetch".into(),
            },
        };
        db.job_set_state(id, &running).unwrap();
        db.job_step_done(id, 1, "reserve").unwrap();
        db.job_step_done(id, 2, "fetch").unwrap();
        db.job_step_done(id, 2, "fetch").unwrap();
        assert_eq!(db.job_completed_steps(id).unwrap(), [1, 2]);
        let row = db.job_get(id).unwrap().unwrap();
        assert_eq!(row.state, running);
        assert_eq!(row.step, 2);
        assert_eq!(db.jobs_unfinished().unwrap().len(), 1);
        let failed = JobState::Failed {
            error: CoreError::network("offline"),
            retryable: true,
        };
        db.job_set_state(id, &failed).unwrap();
        assert!(db.jobs_unfinished().unwrap().is_empty());
        assert!(matches!(
            db.job_get(id).unwrap().unwrap().state,
            JobState::Failed {
                retryable: true,
                ..
            }
        ));
        assert!(db.job_set_state(JobId(999), &JobState::Cancelled).is_err());
    }
}
