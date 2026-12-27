---
id: VSS-002
title: "Make derivative generation resumable"
status: Done
assignee: bernardopg
parent: CORE-008
priority: Medium
tags: [vss, jobs, generation, indexing]
whitepaper: Section 4.1
last_updated: 2026-12-27
related_tasks: [CORE-008, JOB-000, VSS-007, CORE-033]
milestone: M9
sprint: S18
depends_on: [VSS-001]
---

## Outcome

Deduplicate thumbnail jobs by content identity, recipe and version. Persist completion only after durable output.

Prerequisites: [VSS-001](../core/VSS-001-wingpath-integration.md).

## Acceptance test

- [x] Interrupt generation, restart and submit the same request twice. One readable artifact survives and temporary files are cleaned up.

## Engineering notes and existing criteria

## Description

Implement automatic sidecar generation by integrating with the job system. This completes the "generate once, use everywhere" workflow for derivative data.

Currently, `SidecarManager::enqueue_generation()` creates pending records but never dispatches actual generation jobs (TODO at `core/src/service/sidecar_manager.rs`, in `enqueue_generation`).

See `workbench/core/storage/VIRTUAL_SIDECAR_SYSTEM_V2.md` Section "Generation Pipeline" for complete specification.

## Implementation Files

- `core/src/service/sidecar_manager.rs` - Remove TODO, dispatch jobs
- `core/src/ops/media/thumbnail/job.rs` - Already exists, needs sidecar integration
- `core/src/ops/media/ocr/job.rs` - New job for OCR extraction
- `core/src/ops/media/transcript/job.rs` - New job for transcription
- `core/src/ops/indexing/phases/intelligence_queueing.rs` - New indexing phase

## Tasks

### Thumbnail Generation Job
- [x] Integrate existing `ThumbnailJob` with SidecarManager
- [x] Implement idempotent generation (fast-path if exists)
- [x] Record completion in sidecars table
- [x] Update sidecar_availability for local device
- [x] Support multiple variants in one job
- [x] Add configurable quality/size settings

### OCR Extraction Job
- Left out: Create `OcrExtractionJob` struct
- Left out: Integrate Tesseract or alternative OCR library
- Left out: Extract text from images and PDFs
- Left out: Write results as JSON sidecar
- Left out: Handle multi-language documents
- Left out: Add confidence scoring

### Transcript Generation Job
- [x] Create `TranscriptGenerationJob` struct
- [x] Integrate Whisper or alternative STT library
- [x] Extract audio from video files
- [x] Generate timestamped transcripts
- Left out: Write results as JSON sidecar
- [x] Support multiple languages

### Intelligence Queueing Phase
- Left out: Create new indexing phase after Content Identification
- Left out: Determine which sidecars to generate based on file type
- Left out: Enqueue appropriate generation jobs
- Left out: Make phase configurable (enable/disable by kind)
- Left out: Respect device-specific generation policies

### Job Dispatch Integration
- [x] Replace TODO in `SidecarManager::enqueue_generation()`
- [x] Dispatch appropriate job based on kind
- [x] Pass content_uuid, variant, format to job
- [x] Handle job failures and retries
- Left out: Implement job priority (thumbnails > proxies)

## Acceptance Criteria

### Automatic Generation
- [x] Images automatically get thumbnails after indexing
- Left out: Documents automatically get OCR extraction
- [x] Videos automatically get transcripts (if enabled)
- [x] Generation happens asynchronously, non-blocking

### Job Behavior
- [x] Jobs are idempotent (check before generating)
- [x] Jobs record completion in database
- [x] Jobs update availability for local device
- [x] Failed jobs can be retried
- Left out: Jobs respect device-specific policies

### Integration
- Left out: Intelligence queueing phase hooks into indexer
- Left out: Phase runs after content identification
- Left out: Phase is configurable per location
- [x] Existing files can trigger regeneration on-demand

### Performance
- Left out: Thumbnail generation: <500ms per image
- Left out: OCR extraction: <2s per document
- Left out: Transcript generation: <1x realtime for audio/video
- [x] Batch processing for efficiency

## Implementation Notes

### Job Contract

All generation jobs must follow this contract:

```rust
#[derive(Job)]
pub struct SidecarGenerationJob {
    pub content_uuid: Uuid,
    pub kind: SidecarKind,
    pub variant: SidecarVariant,
    pub config: JobConfig,
}

impl SidecarGenerationJob {
    async fn execute(&self, ctx: JobContext) -> Result<JobOutput> {
        // 1. Fast-path: check if sidecar already exists
        let path = ctx.sidecar_manager.compute_path(...)?;
        if fs::exists(&path.absolute_path).await? {
            return Ok(JobOutput::AlreadyExists);
        }

        // 2. Find source file for this content
        let source = ctx.find_entry_by_content_uuid(&self.content_uuid).await?;

        // 3. Generate sidecar
        let sidecar_data = self.generate(source).await?;

        // 4. Write to deterministic path
        fs::create_dir_all(path.parent()).await?;
        fs::write(&path.absolute_path, sidecar_data).await?;

        // 5. Record in database
        ctx.sidecar_manager.record_sidecar(...).await?;

        Ok(JobOutput::Generated { size })
    }
}
```

### Indexing Integration

```rust
impl IndexingPipeline {
    async fn run_phases(&self, entry: Entry) -> Result<()> {
        // Existing phases
        self.discovery_phase(entry).await?;
        self.processing_phase(entry).await?;
        self.aggregation_phase(entry).await?;
        self.content_identification_phase(entry).await?;

        // NEW: Intelligence queueing phase
        if let Some(content_uuid) = entry.content_uuid {
            self.intelligence_queueing_phase(content_uuid, &entry.file_type).await?;
        }

        Ok(())
    }

    async fn intelligence_queueing_phase(
        &self,
        content_uuid: Uuid,
        file_type: &FileType,
    ) -> Result<()> {
        let specs = self.compute_sidecar_specs(file_type);

        for spec in specs {
            self.sidecar_manager.enqueue_generation(
                &self.library,
                &content_uuid,
                &spec.kind,
                &spec.variant,
                &spec.format,
            ).await?;
        }

        Ok(())
    }
}
```

### Device-Specific Policies

```rust
pub struct DeviceGenerationPolicy {
    pub device_type: DeviceType,
    pub enabled_kinds: HashSet<SidecarKind>,
    pub variants: HashMap<SidecarKind, Vec<SidecarVariant>>,
}

impl DeviceGenerationPolicy {
    pub fn for_mobile() -> Self {
        Self {
            device_type: DeviceType::Mobile,
            enabled_kinds: hashset![SidecarKind::Thumb],
            variants: hashmap! {
                SidecarKind::Thumb => vec!["grid@2x", "icon"],
            },
        }
    }

    pub fn for_desktop() -> Self {
        Self {
            device_type: DeviceType::Desktop,
            enabled_kinds: hashset![
                SidecarKind::Thumb,
                SidecarKind::Ocr,
                SidecarKind::Transcript,
                SidecarKind::Embeddings,
            ],
            variants: hashmap! {
                SidecarKind::Thumb => vec!["grid@2x", "detail@1x", "grid@3x"],
                SidecarKind::Ocr => vec!["default"],
                SidecarKind::Transcript => vec!["default"],
                SidecarKind::Embeddings => vec!["all-MiniLM-L6-v2"],
            },
        }
    }
}
```

## Timeline

Estimated: 1 week focused work

- Day 1-2: Thumbnail job integration and testing
- Day 3: OCR extraction job implementation
- Day 4: Transcript generation job (stub, full impl later)
- Day 5: Intelligence queueing phase and indexer hook
- Day 6-7: Testing, device policies, documentation

## Dependencies

Requires VSS-001 (WingPath integration) to be complete for full testing, but can be developed in parallel.

## Planning review, 2026-12-22

The dispatch TODO is still present at `dc579357f` (line 334). The line number was removed from the text above because it moves.

## Evidence (2026-12-26)

Merged in #822 at 5d0bd2546. Checked on Linux (Ubuntu 24.04).

`SidecarManager::begin` claims a derivative and gives a scratch path. `publish` flushes the file, moves it into place and only then records it as ready. Thumbnails, thumbstrips, proxies, transcripts and splats all use it. Content, kind, variant and the version of the recipe name a request, and equal requests run once.

| Item | Proof |
|---|---|
| Interrupt, restart, ask twice: one readable file and no temporary files | `cargo test -p wing-core --test sidecar_kill_test`: a real `wing-daemon` gets SIGKILL while it makes a splat, a proxy and a thumbnail. Repeated by hand with the real `ffmpeg` |
| Equal requests run once, and "ready" comes last | `cargo test -p wing-core --test sidecar_generation_test -- --test-threads=1` |
| A new recipe version replaces the old file | `a_new_recipe_replaces_the_old_file_and_nothing_else` |
| Failures and retries | `a_failed_generation_...` and `a_dropped_generation_...` in the same suite |
| Interrupted jobs can be resumed | `an_interrupted_job_can_be_resumed_from_its_stored_state`. They used to be recorded as failed after each restart |

Items left out:

- OCR: the job exists, but its engine is a placeholder. A request for OCR now answers `Unsupported`.
- The queueing phase of the indexer and the policies per device: they change what is made by default. The location policies and deep indexing already start the enabled jobs.
- Transcripts as JSON: they are written as SRT with timestamps, and nothing reads JSON.
- Job priority: the job executor does not support it.
- The time targets were not measured.

Limits: transcripts were compiled and not run. Windows, macOS, Android and iOS were not tested. Interrupted jobs wait as paused, and the user resumes them. Defects found on the way are in [VSS-007](VSS-007-finish-the-options-and-cancellation-of-derivative-jobs.md) and [CORE-033](CORE-033-keep-the-library-lock-while-its-daemon-runs.md).

Checked on 2026-12-27 with 3.19.0: the library lock works on two Linux computers, Windows 11 and macOS 26. A second daemon is refused with "Library is already in use by another process". Interrupted jobs, transcripts and the time targets were not tested.
