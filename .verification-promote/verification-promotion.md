# Verification promotion handoff checklist

- [ ] Identify the recurring failure, the change under verification, and the project's existing verification command.
- [ ] Confirm that the failing case fails for the intended reason before the fix, passes after it, and that a similar allowed case still passes.
- [ ] Run the applicable checks against the current files and record the commands, exit codes, and cases exercised. A skipped check or zero matching cases does not count as a pass.
- [ ] Record any untested boundaries. Call a check merge-gated only when the existing CI job runs it and the job is required for merge. Otherwise, record the evidence as local-only.
- [ ] Capture the result using the skill's `templates/promotion-record.yaml`. Keep the evidence with the project.
