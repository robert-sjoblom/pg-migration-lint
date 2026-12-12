---
layout: default
title: SonarQube Integration
---

# SonarQube Integration

pg-migration-lint can produce SonarQube Generic Issue Import JSON alongside SARIF. Since the `--format` CLI flag accepts only a single format, use a configuration file to produce multiple formats simultaneously.

## Configuration

Create or update your `pg-migration-lint.toml`:

```toml
[output]
formats = ["sarif", "sonarqube"]
```

The SonarQube JSON file is written to `findings.json` in `[output] dir`, which defaults to `build/reports/migration-lint`. A relative `dir` is resolved against the directory of the config file, not the working directory: with the config file in the repository root the report is `build/reports/migration-lint/findings.json` there, and with `--config ci/pg-migration-lint.toml` it is `ci/build/reports/migration-lint/findings.json`. Point `sonar.externalIssuesReportPaths` below at the same file.

## SonarQube scanner setup

Configure your SonarQube scanner to import the findings. Add this to your `sonar-project.properties`:

```properties
sonar.externalIssuesReportPaths=build/reports/migration-lint/findings.json
```

> **Note:** In Java projects (and some other language plugins), SonarQube does not index `.xml` or `.sql` files by default. If findings reference files that SonarQube has not indexed, they will be silently dropped from the report. Add the relevant extensions to `sonar.sources` or use `sonar.inclusions` to ensure your migration files are covered -- for example: `sonar.inclusions=src/**,db/migrations/**`.

## GitHub Actions example

In your GitHub Actions workflow, run the linter before the SonarQube scanner step. These steps follow the "List changed migration files" and "Download pg-migration-lint" steps of the [workflow without the Action](github-actions#alternative-run-the-binary-without-the-action), which write the changed paths to a file, one per line, and download the Linux x86_64 binary:

{% raw %}
```yaml
      - name: Run migration linter
        if: steps.changes.outputs.found == 'true'
        run: |
          ./pg-migration-lint \
            --changed-files-from "$RUNNER_TEMP/changed-migrations.txt" \
            --fail-on critical

      - name: SonarQube Scan
        uses: SonarSource/sonarqube-scan-action@v8
        env:
          SONAR_TOKEN: ${{ secrets.SONAR_TOKEN }}
          SONAR_HOST_URL: ${{ vars.SONAR_HOST_URL }}  # SonarQube Server only; leave out for SonarQube Cloud
```
{% endraw %}

The changed file names come from the pull request, so the linter reads them from a file. Never interpolate them into the script with a workflow expression.

When using the config file, the `--format` flag is not needed -- the tool reads formats from `[output].formats` in the config.

## Severity

The Generic Issue Import format carries severity on the rule, not on the issue, so every issue is imported at its rule's default severity and impact. A finding that pg-migration-lint reports at a lower severity is not lowered in SonarQube. This affects findings in down migrations, which the text output and `--fail-on` treat as INFO and SARIF reports at level `note`, and the statements that PGM006, PGM007 and PGM020 report below their default severity. SARIF has one level, `note`, for both MINOR and INFO, so a MINOR rule's finding that is lowered to INFO looks the same there as one that is not. To keep down migrations out of SonarQube when you pass a changed file list, leave them out of it. Without `--changed-files` or `--changed-files-from` every migration file is linted, down migrations included, and the only way is to keep those files out of the SonarQube analysis, for example with `sonar.exclusions`.

## Repeated findings

When one rule fires at least `group_threshold` times in one file (default 5, set under `[output]`), the findings are imported as one issue. The lowest-line finding is the primary location and the others are secondary locations, each with its own message. The issue's effort is the rule's effort times the number of findings in the group. Set `group_threshold = 0` to import one issue per finding.
