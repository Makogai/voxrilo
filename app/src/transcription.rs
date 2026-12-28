//! Collects the text of one session from several recognition jobs.
//!
//! Each pause starts a job for everything said since the last segment. If
//! nothing more is said, its result is final and ready early. If speech goes
//! on, a short job is dropped, while a long one becomes a finished segment, so
//! long dictations do not have to be recognized all at once at the end.

/// Shorter segments would lose too much context at the cut.
const MIN_SEGMENT_SAMPLES: usize = 15 * 16_000;

pub type JobId = u64;

#[derive(Debug, PartialEq, Eq)]
pub enum Resumed {
    /// The job's work is of no use.
    Drop,
    /// The job's audio, up to this sample, is a finished segment.
    Keep {
        end: usize,
        recognized: bool,
    },
    Nothing,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    /// Speech has already gone on after it.
    Segment,
    Draft,
}

struct Job<R> {
    id: JobId,
    samples: usize,
    end: usize,
    result: Option<R>,
}

pub struct Transcription<R> {
    segments: Vec<Job<R>>,
    /// Covers everything said so far, unless speech goes on.
    draft: Option<Job<R>>,
    finishing: bool,
}

impl<R> Default for Transcription<R> {
    fn default() -> Self {
        Self {
            segments: Vec::new(),
            draft: None,
            finishing: false,
        }
    }
}

impl<R> Transcription<R> {
    /// Registers a job over `samples` samples ending at `end`.
    pub fn started(&mut self, id: JobId, samples: usize, end: usize) {
        self.draft = Some(Job {
            id,
            samples,
            end,
            result: None,
        });
    }

    pub fn resumed(&mut self) -> Resumed {
        match self.draft.take() {
            None => Resumed::Nothing,
            Some(job) if job.samples >= MIN_SEGMENT_SAMPLES => {
                let (end, recognized) = (job.end, job.result.is_some());
                self.segments.push(job);
                Resumed::Keep { end, recognized }
            }
            Some(_) => Resumed::Drop,
        }
    }

    /// Gives up the job that covers the end of the recording.
    pub fn drop_draft(&mut self) {
        self.draft = None;
    }

    /// Whether a job already covers the end of the recording.
    pub fn has_draft(&self) -> bool {
        self.draft.is_some()
    }

    /// No more jobs will be added.
    pub fn finish(&mut self) {
        self.finishing = true;
    }

    /// Stores a result and tells what it covers. Those of dropped jobs are
    /// ignored.
    pub fn completed(&mut self, id: JobId, result: R) -> Option<Part> {
        let segment = self.segments.iter_mut().find(|j| j.id == id);
        let (job, part) = match segment {
            Some(job) => (job, Part::Segment),
            None => (self.draft.as_mut().filter(|j| j.id == id)?, Part::Draft),
        };
        job.result = Some(result);
        Some(part)
    }

    /// All results in order, once the recording is finished and all are in.
    pub fn take(&mut self) -> Option<Vec<R>> {
        let done = self
            .segments
            .iter()
            .chain(&self.draft)
            .all(|j| j.result.is_some());
        if !self.finishing || !done {
            return None;
        }
        let all = std::mem::take(self);
        Some(
            all.segments
                .into_iter()
                .chain(all.draft)
                .filter_map(|j| j.result)
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: usize = MIN_SEGMENT_SAMPLES;

    #[test]
    fn draft_from_the_last_pause_is_the_final_text() {
        let mut t = Transcription::default();
        t.started(1, 100, 100);
        t.completed(1, "hi");
        assert_eq!(t.take(), None);
        t.finish();
        assert_eq!(t.take(), Some(vec!["hi"]));
        assert_eq!(t.take(), None);
    }

    #[test]
    fn short_draft_is_replaced_when_speech_goes_on() {
        let mut t = Transcription::default();
        t.started(1, 100, 100);
        assert_eq!(t.resumed(), Resumed::Drop);
        t.started(2, 200, 200);
        t.finish();
        assert_eq!(t.completed(1, "half"), None);
        assert_eq!(t.take(), None);
        t.completed(2, "whole");
        assert_eq!(t.take(), Some(vec!["whole"]));
    }

    #[test]
    fn long_drafts_become_segments_and_stay_in_order() {
        let mut t = Transcription::default();
        t.started(1, LONG, LONG);
        assert_eq!(
            t.resumed(),
            Resumed::Keep {
                end: LONG,
                recognized: false
            }
        );
        assert_eq!(t.resumed(), Resumed::Nothing);
        t.started(2, 50, LONG + 50);
        t.finish();
        assert_eq!(t.completed(2, "second"), Some(Part::Draft));
        assert_eq!(t.take(), None);
        assert_eq!(t.completed(1, "first"), Some(Part::Segment));
        assert_eq!(t.take(), Some(vec!["first", "second"]));
    }
}
