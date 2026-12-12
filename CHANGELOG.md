# Changelog

## [2.17.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.16.2...v2.17.0) (2026-12-12)


### Features

* **action:** add a version input that chooses the release binary ([#390](https://github.com/robert-sjoblom/pg-migration-lint/issues/390)) ([aadea8d](https://github.com/robert-sjoblom/pg-migration-lint/commit/aadea8dbea09c166f8986c934ebdc395689e41d0))
* **action:** add Marketplace branding ([28da17e](https://github.com/robert-sjoblom/pg-migration-lint/commit/28da17ee16ca1ef77f69fcec57999bd7df1a81c9)), closes [#303](https://github.com/robert-sjoblom/pg-migration-lint/issues/303)
* **action:** moving v2 major tag and vN ref resolution ([#317](https://github.com/robert-sjoblom/pg-migration-lint/issues/317)) ([4287c5f](https://github.com/robert-sjoblom/pg-migration-lint/commit/4287c5f5f747fb027d448b9fd1cb3bfa009fece0)), closes [#305](https://github.com/robert-sjoblom/pg-migration-lint/issues/305)
* add PGM026 for several partitioned parents locked in one transaction ([#314](https://github.com/robert-sjoblom/pg-migration-lint/issues/314)) ([719d9e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/719d9e24b58cb3d6f1992960bd4f0bff08a2bf9d)), closes [#308](https://github.com/robert-sjoblom/pg-migration-lint/issues/308)
* add PGM027 ([00378d7](https://github.com/robert-sjoblom/pg-migration-lint/commit/00378d71435e5928e4ffdced14591438b4f6f70d))
* **catalog:** schema-qualified relation keys and pg-generated names ([#257](https://github.com/robert-sjoblom/pg-migration-lint/issues/257)) ([90fb933](https://github.com/robert-sjoblom/pg-migration-lint/commit/90fb9331f4d4420b00d5cf7f0159c2cac1084a3e))
* group repeated findings of one rule per file ([a39be93](https://github.com/robert-sjoblom/pg-migration-lint/commit/a39be935635522f98e069d2ab7566edf8f731fe0)), closes [#294](https://github.com/robert-sjoblom/pg-migration-lint/issues/294)
* **input:** lint a down migration against the schema after its up ([#348](https://github.com/robert-sjoblom/pg-migration-lint/issues/348)) ([6463374](https://github.com/robert-sjoblom/pg-migration-lint/commit/6463374113a922403f7db98000764fe690260a64))
* **parser:** add TransactionControl IR node for BEGIN, COMMIT and ROLLBACK ([0cb66cf](https://github.com/robert-sjoblom/pg-migration-lint/commit/0cb66cf822f20ea5fb69c9e1e5e5dbf87d82a945)), closes [#306](https://github.com/robert-sjoblom/pg-migration-lint/issues/306)
* **parser:** upgrade pg_query to 18.1 and parse PG 18 table-level NOT NULL ([#335](https://github.com/robert-sjoblom/pg-migration-lint/issues/335)) ([462f153](https://github.com/robert-sjoblom/pg-migration-lint/commit/462f1534fa9d732ab2155f8a187be68b002b0823)), closes [#288](https://github.com/robert-sjoblom/pg-migration-lint/issues/288)
* **pgm003:** detect DETACH/REINDEX CONCURRENTLY in transactions ([2a4ba41](https://github.com/robert-sjoblom/pg-migration-lint/commit/2a4ba414f41cfb4af1448b5ce25763640a81873d))
* **pgm024:** add PGM024 rule for partition lock hazard ([#233](https://github.com/robert-sjoblom/pg-migration-lint/issues/233)) ([ab5590d](https://github.com/robert-sjoblom/pg-migration-lint/commit/ab5590dfc3712e1bf14d5211ba149b57b272302d))
* **pgm026:** count plain DETACH PARTITION and measure the lock claims ([f3b175b](https://github.com/robert-sjoblom/pg-migration-lint/commit/f3b175b9ba116ac1769982efb803c9cc188a0f42))
* **pgm027:** report CREATE INDEX onto a name already taken ([23fa5de](https://github.com/robert-sjoblom/pg-migration-lint/commit/23fa5dee8824dfd6e6416ac5c4941ff13d0cfbf7)), closes [#302](https://github.com/robert-sjoblom/pg-migration-lint/issues/302)
* **rules:** add PGM025 - DROP COLUMN silently removes EXCLUDE constraint ([#245](https://github.com/robert-sjoblom/pg-migration-lint/issues/245)) ([a145b4b](https://github.com/robert-sjoblom/pg-migration-lint/commit/a145b4b520207341a69420991cd2b77832450f2c))
* **rules:** add transaction windows to LintContext ([5c774ad](https://github.com/robert-sjoblom/pg-migration-lint/commit/5c774ad9201df3cc4ba8bb5edb1231459aaf7687)), closes [#307](https://github.com/robert-sjoblom/pg-migration-lint/issues/307)
* **rules:** defer rejected statements to PGM027 only while it is enabled ([#330](https://github.com/robert-sjoblom/pg-migration-lint/issues/330)) ([8422f74](https://github.com/robert-sjoblom/pg-migration-lint/commit/8422f74e76f76dfb321fa87ce561dea9022b6c61)), closes [#263](https://github.com/robert-sjoblom/pg-migration-lint/issues/263) [#264](https://github.com/robert-sjoblom/pg-migration-lint/issues/264)
* **rules:** disable idempotency rules by default ([e95b1e6](https://github.com/robert-sjoblom/pg-migration-lint/commit/e95b1e639a4b08a990d9250a7b9a860d2244573a))


### Bug Fixes

* **action:** fail early on runners that are not Linux x86_64 ([#310](https://github.com/robert-sjoblom/pg-migration-lint/issues/310)) ([1fbe29e](https://github.com/robert-sjoblom/pg-migration-lint/commit/1fbe29edede67985181c83a9023f031d9cab422e)), closes [#304](https://github.com/robert-sjoblom/pg-migration-lint/issues/304)
* **action:** never swap a pinned release or skip a listed checksum, and build releases with least privilege ([#384](https://github.com/robert-sjoblom/pg-migration-lint/issues/384)) ([1d95563](https://github.com/robert-sjoblom/pg-migration-lint/commit/1d955637b3966370030d89f98cc7cb86df07777b))
* **catalog:** back UNIQUE constraints with a synthetic index ([a4e3dd7](https://github.com/robert-sjoblom/pg-migration-lint/commit/a4e3dd7f0fdeadf91643ec48ac6ef338fce680b3))
* **catalog:** scope index names per schema and replay ALTER INDEX RENAME ([281e221](https://github.com/robert-sjoblom/pg-migration-lint/commit/281e2211e710d4fa84562106d24dcce4237de176))
* **catalog:** track EXCLUDE constraint columns ([191b14b](https://github.com/robert-sjoblom/pg-migration-lint/commit/191b14ba0f81428f0090a63ff5be932b0b35a4db))
* **ci:** correct generator scripts to avoid dates, add support for pg19 ([a6bde89](https://github.com/robert-sjoblom/pg-migration-lint/commit/a6bde8901d2be725c9a8861c8935677f710527f1))
* **cli:** --validate-config checks that the migration paths exist ([#485](https://github.com/robert-sjoblom/pg-migration-lint/issues/485)) ([c329216](https://github.com/robert-sjoblom/pg-migration-lint/commit/c329216ac5197e8691b6784f8ab97e378a60a56a))
* **cli:** make --list-rules show effective state under --config ([25d736a](https://github.com/robert-sjoblom/pg-migration-lint/commit/25d736a4baff6cb564d4cfaea2cc6388fa4f88e5))
* **cli:** print how many migration files were linted ([#494](https://github.com/robert-sjoblom/pg-migration-lint/issues/494)) ([9af7fc8](https://github.com/robert-sjoblom/pg-migration-lint/commit/9af7fc8983c172c4501100000bbfd65908445aa8))
* **cli:** print the cause of an error once ([#484](https://github.com/robert-sjoblom/pg-migration-lint/issues/484)) ([56ae8d4](https://github.com/robert-sjoblom/pg-migration-lint/commit/56ae8d44fec827d540a9628f096f68600c3222a9))
* **cli:** start every warning on stderr with Warning: ([#483](https://github.com/robert-sjoblom/pg-migration-lint/issues/483)) ([d8974da](https://github.com/robert-sjoblom/pg-migration-lint/commit/d8974dab91a5d23fb29d62082ebb907d5414576f))
* do not panic on a statement ending in a multibyte character, and default migrations.paths in a partial [migrations] section ([#380](https://github.com/robert-sjoblom/pg-migration-lint/issues/380)) ([f926c39](https://github.com/robert-sjoblom/pg-migration-lint/commit/f926c3992c55220ed4dce4233e1c662605375b55))
* **github-review:** keep findings visible when comments cannot be posted, and cap the summary comment ([#386](https://github.com/robert-sjoblom/pg-migration-lint/issues/386)) ([4936beb](https://github.com/robert-sjoblom/pg-migration-lint/commit/4936bebd5817a92a9076fb36c75fba4ef0e1027e))
* **github-review:** read the API base URL from GITHUB_API_URL for GitHub Enterprise Server ([#415](https://github.com/robert-sjoblom/pg-migration-lint/issues/415)) ([10e12eb](https://github.com/robert-sjoblom/pg-migration-lint/commit/10e12eb35445abe698eaa3e3bc897447cffa360c))
* **input:** detect down migrations with mixed-case SQL extensions ([#376](https://github.com/robert-sjoblom/pg-migration-lint/issues/376)) ([879cd3a](https://github.com/robert-sjoblom/pg-migration-lint/commit/879cd3aefa7943683c29991d045c53b12bcc497d))
* **input:** order migration files by filename with digit runs as numbers ([#468](https://github.com/robert-sjoblom/pg-migration-lint/issues/468)) ([9f93399](https://github.com/robert-sjoblom/pg-migration-lint/commit/9f93399ac7cdf434624548f2ef2ea1e873366c93))
* **input:** skip a UTF-8 byte order mark at the start of a migration file ([#469](https://github.com/robert-sjoblom/pg-migration-lint/issues/469)) ([b6c47ca](https://github.com/robert-sjoblom/pg-migration-lint/commit/b6c47cab756f3ee985e90bf8eb66400f2b4dba40))
* **liquibase:** report why each loader failed when the auto strategy fails ([#413](https://github.com/robert-sjoblom/pg-migration-lint/issues/413)) ([f18332d](https://github.com/robert-sjoblom/pg-migration-lint/commit/f18332db0e48c9ef7db8a82743f5b693c9bee8a3))
* minor fixes in preparation of schema layout rework ([#255](https://github.com/robert-sjoblom/pg-migration-lint/issues/255)) ([2a4e65b](https://github.com/robert-sjoblom/pg-migration-lint/commit/2a4e65b157d8d938bb70636e2b28e0bbd32761b1))
* **output:** report paths without ./, strip_prefix on that path, and valid SARIF uris ([#416](https://github.com/robert-sjoblom/pg-migration-lint/issues/416)) ([8ef35de](https://github.com/robert-sjoblom/pg-migration-lint/commit/8ef35de4a49768b1475efba87395e9fb46ca49e0))
* **parser:** index a file's newlines once instead of rescanning it for every statement ([#501](https://github.com/robert-sjoblom/pg-migration-lint/issues/501)) ([b9ce0dc](https://github.com/robert-sjoblom/pg-migration-lint/commit/b9ce0dc31037e18368da29e9789d63fcf45c2fc6))
* **parser:** keep byte offsets when uppercasing for table hints ([#297](https://github.com/robert-sjoblom/pg-migration-lint/issues/297)) ([0031aef](https://github.com/robert-sjoblom/pg-migration-lint/commit/0031aefc104e74ffa5700b731c89eafea5f990c9))
* **parser:** split quoted names in the table hint outside quotes ([#325](https://github.com/robert-sjoblom/pg-migration-lint/issues/325)) ([f7c5abe](https://github.com/robert-sjoblom/pg-migration-lint/commit/f7c5abef00c4d5576394e0f261ded48ce58a5a5e)), closes [#289](https://github.com/robert-sjoblom/pg-migration-lint/issues/289)
* **parser:** store parenthesized plain index column as a column ([42b4235](https://github.com/robert-sjoblom/pg-migration-lint/commit/42b4235d859bf844a99eb0d7f05990b5738338f7)), closes [#286](https://github.com/robert-sjoblom/pg-migration-lint/issues/286)
* **parser:** use the complete column walker for index and partition key expressions ([#321](https://github.com/robert-sjoblom/pg-migration-lint/issues/321)) ([ba38974](https://github.com/robert-sjoblom/pg-migration-lint/commit/ba38974407f80d71609d9dae5a36a217b795d4fe)), closes [#285](https://github.com/robert-sjoblom/pg-migration-lint/issues/285)
* **pgm003:** use transaction windows instead of the per-file flag ([a2d508b](https://github.com/robert-sjoblom/pg-migration-lint/commit/a2d508bee47aeabf549bd25dc4de4826bf961f0f)), closes [#291](https://github.com/robert-sjoblom/pg-migration-lint/issues/291)
* **pgm008:** do not report identity and generated columns ([#420](https://github.com/robert-sjoblom/pg-migration-lint/issues/420)) ([94e7a06](https://github.com/robert-sjoblom/pg-migration-lint/commit/94e7a06124fed8536afba0b0221ccbb0b470ca3d))
* **pgm013:** stay silent after a valid CHECK proving not-null ([#326](https://github.com/robert-sjoblom/pg-migration-lint/issues/326)) ([0510ee5](https://github.com/robert-sjoblom/pg-migration-lint/commit/0510ee59488e1df4311d6afc44a2141e6b6dca2e)), closes [#269](https://github.com/robert-sjoblom/pg-migration-lint/issues/269)
* **pgm023:** do not advise combining DROP CONSTRAINT with an earlier SET NOT NULL ([#347](https://github.com/robert-sjoblom/pg-migration-lint/issues/347)) ([390b5d3](https://github.com/robert-sjoblom/pg-migration-lint/commit/390b5d3e3e974264dc44676daedc1920becd6042)), closes [#340](https://github.com/robert-sjoblom/pg-migration-lint/issues/340)
* **pgm024:** address final review findings — docs count, TODO.md, e2e guard test, effort estimate ([cda0c91](https://github.com/robert-sjoblom/pg-migration-lint/commit/cda0c9103eb5470143147af5e62bdca3cacfbc6f))
* **pgm024:** do not report a partition statement whose parent the same migration drops ([#349](https://github.com/robert-sjoblom/pg-migration-lint/issues/349)) ([0f57c92](https://github.com/robert-sjoblom/pg-migration-lint/commit/0f57c924f083030e09317fd275f8586e922cef21))
* **pgm027:** temporary tables take no names from permanent relations or later migrations ([#351](https://github.com/robert-sjoblom/pg-migration-lint/issues/351)) ([177bf30](https://github.com/robert-sjoblom/pg-migration-lint/commit/177bf30c259b67837a30ce9d0ac741df6f763d6b))
* **pgm501:** find an index renamed before it is dropped ([#329](https://github.com/robert-sjoblom/pg-migration-lint/issues/329)) ([d0de063](https://github.com/robert-sjoblom/pg-migration-lint/commit/d0de063689603061183aba4b7172370a0b588d03))
* **pgm501:** stop flagging FK partial index coverage as seq scan ([#228](https://github.com/robert-sjoblom/pg-migration-lint/issues/228)) ([bef33e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/bef33e291a885c5fda20d9f1e4ee8479f1615ad1))
* **pgm501:** tighten and correct the no-covering index message ([#230](https://github.com/robert-sjoblom/pg-migration-lint/issues/230)) ([2ff2f2b](https://github.com/robert-sjoblom/pg-migration-lint/commit/2ff2f2bf4e0e2a9a8f7b8ad0679de81deb16bf14))
* **pgm505:** report every RENAME COLUMN, not one per table ([#422](https://github.com/robert-sjoblom/pg-migration-lint/issues/422)) ([38be9a5](https://github.com/robert-sjoblom/pg-migration-lint/commit/38be9a5e79cbb5f0c24527a72f9bcfb45bfab6b3))
* **pipeline:** down migrations never change the replayed schema ([#337](https://github.com/robert-sjoblom/pg-migration-lint/issues/337)) ([3a8d0b2](https://github.com/robert-sjoblom/pg-migration-lint/commit/3a8d0b26009337c37d45e3694ef25b018427dc51))
* **replay:** skip ADD ... USING INDEX of another table's index ([7b59f91](https://github.com/robert-sjoblom/pg-migration-lint/commit/7b59f91e4432ee517237b709314a6ebc1b7eb07e))
* **rules:** judge DROP COLUMN constraint loss against the schema just before the statement ([#350](https://github.com/robert-sjoblom/pg-migration-lint/issues/350)) ([fed841d](https://github.com/robert-sjoblom/pg-migration-lint/commit/fed841dfa3ad756df8453aaae8c927e61766b62f))
* **rules:** pgm501 doesn't fire on hash index ([3f2f638](https://github.com/robert-sjoblom/pg-migration-lint/commit/3f2f638e6759e249c1368dabe18029adf3c4f929))
* **sarif:** describe a rule by its own title and default severity, not by its first finding ([#385](https://github.com/robert-sjoblom/pg-migration-lint/issues/385)) ([c41441e](https://github.com/robert-sjoblom/pg-migration-lint/commit/c41441e2f0b1ced8c51cd70e7d246d3d1079bd96))
* **suppress:** address review findings ([#414](https://github.com/robert-sjoblom/pg-migration-lint/issues/414)) ([775de4c](https://github.com/robert-sjoblom/pg-migration-lint/commit/775de4cb187f273757eb81fdf2683f236468b148))
* **suppress:** say an unknown rule ID is in a suppress-file comment, not the config file ([#482](https://github.com/robert-sjoblom/pg-migration-lint/issues/482)) ([177238d](https://github.com/robert-sjoblom/pg-migration-lint/commit/177238df0f5f6406dc09697df49decbe9072e064))

## [2.16.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.16.1...v2.16.2) (2026-09-08)


### Bug Fixes

* **main:** normalize leading ./ ([#226](https://github.com/robert-sjoblom/pg-migration-lint/issues/226)) ([335eafa](https://github.com/robert-sjoblom/pg-migration-lint/commit/335eafa384046621bab820f4b4578348d3f2148c))

## [2.16.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.16.0...v2.16.1) (2026-09-08)


### Bug Fixes

* **action:** stop naming the action-repo/ref capture vars GITHUB_* ([be259c3](https://github.com/robert-sjoblom/pg-migration-lint/commit/be259c3b19f67f622a13df3ab8955e386b6573ad))

## [2.16.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.15.0...v2.16.0) (2026-09-08)


### Features

* add github action ([#223](https://github.com/robert-sjoblom/pg-migration-lint/issues/223)) ([0fad886](https://github.com/robert-sjoblom/pg-migration-lint/commit/0fad886c2226bb93f342a5ef6af861f005a19a52))


### Bug Fixes

* reword pgm004 to be more explicit about child partitions ([2e97836](https://github.com/robert-sjoblom/pg-migration-lint/commit/2e97836311bae5e2622334fa19116428aaa5d079))
* update anyhow ([ed69dc7](https://github.com/robert-sjoblom/pg-migration-lint/commit/ed69dc7e0c5ae0b9a0d557713cf6e91cf8d3c197))
* update wording on pgm023 ([#220](https://github.com/robert-sjoblom/pg-migration-lint/issues/220)) ([20eb37c](https://github.com/robert-sjoblom/pg-migration-lint/commit/20eb37c5a1040e13b85ecd22677e9f939eac4c0b))

## [2.15.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.6...v2.15.0) (2026-03-13)


### Features

* **rules:** add PGM023 — multiple ALTER TABLE statements on same table ([da1a52b](https://github.com/robert-sjoblom/pg-migration-lint/commit/da1a52b407798c3226b9563fb860a6c2e7823471))

## [2.14.6](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.5...v2.14.6) (2026-03-12)


### Bug Fixes

* **config:** add --validate-config as CLI argument ([87b935b](https://github.com/robert-sjoblom/pg-migration-lint/commit/87b935bd5a70aaf07bf7a5de616e519bfde88304))

## [2.14.5](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.4...v2.14.5) (2026-03-09)


### Bug Fixes

* **rules:** deduplicate findings per (rule, table) per migration unit ([#174](https://github.com/robert-sjoblom/pg-migration-lint/issues/174)) ([d187b82](https://github.com/robert-sjoblom/pg-migration-lint/commit/d187b82256fa3e60e79bb58be4d648b8b558e1ff))

## [2.14.4](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.3...v2.14.4) (2026-03-06)


### Bug Fixes

* **parser:** correctly extract column names from expression-based partition keys ([bda3ac3](https://github.com/robert-sjoblom/pg-migration-lint/commit/bda3ac396c316fd9a5156076b3fabb2663ef18fa))

## [2.14.3](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.2...v2.14.3) (2026-03-05)


### Bug Fixes

* **constraints:** drop unique indexes when unique constraint is dropped ([1122b6d](https://github.com/robert-sjoblom/pg-migration-lint/commit/1122b6ddcb2d08467a30374fb88b0310b16e6e89))

## [2.14.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.1...v2.14.2) (2026-03-05)


### Bug Fixes

* drop bidirectional partition map support, derive on request ([3473287](https://github.com/robert-sjoblom/pg-migration-lint/commit/3473287382d7af90c2a3c7962ce99999f7d81205))

## [2.14.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.0...v2.14.1) (2026-03-04)


### Bug Fixes

* NOT VALID CHECK suppression in PGM005, custom-named PK drop in catalog ([97a5425](https://github.com/robert-sjoblom/pg-migration-lint/commit/97a54251195a15e9c720c42c4456407bb93303fd))

## [2.14.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.13.0...v2.14.0) (2026-03-02)


### Features

* **catalog:** add DropNotNull, DropConstraint, ValidateConstraint support ([3516094](https://github.com/robert-sjoblom/pg-migration-lint/commit/351609453dd28cb11bb19986730046b31001f8eb))
* **catalog:** add SET/DROP DEFAULT support and index access method tracking ([169c71b](https://github.com/robert-sjoblom/pg-migration-lint/commit/169c71b04deb045968c0344fec3d947fbdbefc80))
* **rules:** add PGM023 -- VACUUM FULL on existing table ([5e75bf8](https://github.com/robert-sjoblom/pg-migration-lint/commit/5e75bf808a2717e976f9371f35750ebf2601df99))
* **rules:** add PGM024 — REINDEX without CONCURRENTLY ([5c587af](https://github.com/robert-sjoblom/pg-migration-lint/commit/5c587afcca67e266a971322631dc1ce2a6edc7c1))
* **rules:** add PGM107 — integer primary key detection ([5cf0d12](https://github.com/robert-sjoblom/pg-migration-lint/commit/5cf0d1240aa1959ca09cd46a9baacf566bc10171))
* **rules:** add PGM108 — prefer text over varchar(n) ([3da0c6d](https://github.com/robert-sjoblom/pg-migration-lint/commit/3da0c6d8f080912812685176ae829a962e22a343))
* **rules:** add PGM109 — floating-point column type ([4844118](https://github.com/robert-sjoblom/pg-migration-lint/commit/484411855f0fdfefdabe40c3e2e766b2335ac8ec))
* **rules:** add PGM507 — DROP NOT NULL on existing table ([4277d1c](https://github.com/robert-sjoblom/pg-migration-lint/commit/4277d1cda633d2b6ef4d12da09bc4537916191a7))
* **rules:** add PGM508 — duplicate/redundant index detection ([1b4553f](https://github.com/robert-sjoblom/pg-migration-lint/commit/1b4553fbd6ac0ab8fde702898fae953eddc1615f))
* **rules:** add PGM509 — mixed-case identifiers or reserved words ([fce0f61](https://github.com/robert-sjoblom/pg-migration-lint/commit/fce0f619533714a3b298dacebf26fce72c015d6d))


### Bug Fixes

* **rules:** correct lock level and volatile functions ([264d9a6](https://github.com/robert-sjoblom/pg-migration-lint/commit/264d9a6df13fac02ab5d3c04892b13324dea56db))
* **rules:** use pgm021 and pgm022 instead of 23/24 ([d3e39cb](https://github.com/robert-sjoblom/pg-migration-lint/commit/d3e39cbd7d6b9e9fce9e97265d6131f735bc33d9))

## [2.13.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.12.0...v2.13.0) (2026-02-27)


### Features

* **rules:** add PGM205 — DROP SCHEMA CASCADE ([6d553a1](https://github.com/robert-sjoblom/pg-migration-lint/commit/6d553a1baa6bf536c7a7dcbeee53ab5078796c43))

## [2.12.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.11.0...v2.12.0) (2026-02-27)


### Features

* **rules:** add PGM019 — ADD EXCLUDE constraint on existing table ([97932e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/97932e23a0dd54e2260bc4845dbdaa5ebf25bab1))
* **rules:** add PGM020 — DISABLE TRIGGER on tables ([1af3cd7](https://github.com/robert-sjoblom/pg-migration-lint/commit/1af3cd78601894e5b00d1b747cc16c8d4ffe20b9))


### Bug Fixes

* **ci:** add explicit permissions block to workflows ([#129](https://github.com/robert-sjoblom/pg-migration-lint/issues/129)) ([8fd0f19](https://github.com/robert-sjoblom/pg-migration-lint/commit/8fd0f19dcf884248675d996191fa6ca950940ca2))
* **rules:** remove bit(N)-&gt;bit(M) from PGM007 safe-widening list ([ed0cdba](https://github.com/robert-sjoblom/pg-migration-lint/commit/ed0cdba62a31d1277f51bcbb9cb8471724eed81a))

## [2.11.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.10.0...v2.11.0) (2026-02-26)


### Features

* **rules:** add ALTER INDEX ATTACH PARTITION support ([a22d29b](https://github.com/robert-sjoblom/pg-migration-lint/commit/a22d29b0a87c97a0360a42c76a053d3c197f893e))
* **rules:** make PGM005 CHECK matching partition-column-aware ([39c208e](https://github.com/robert-sjoblom/pg-migration-lint/commit/39c208e20eaa807d84734951f06ceefa70df44f6))

## [2.10.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.9.0...v2.10.0) (2026-02-25)


### Features

* **catalog:** add partition awareness to IR, parser, catalog, and replay ([07ced02](https://github.com/robert-sjoblom/pg-migration-lint/commit/07ced02b5bb4a2684ff24bd6bc3ad20e819c6527))
* **rules:** add PGM004 and PGM005 partition rules ([d73bf24](https://github.com/robert-sjoblom/pg-migration-lint/commit/d73bf24c4e2755a2e4fca8ceabfc75027fb0d75a))
* **rules:** make PGM001, PGM501, PGM502, PGM503 partition-aware (Pass 2) ([145a40d](https://github.com/robert-sjoblom/pg-migration-lint/commit/145a40d4678f3720b8d9cdb7cb704669364cb79b))

## [2.9.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.8.0...v2.9.0) (2026-02-23)


### Features

* add SonarQube native plugin design document ([144e4fc](https://github.com/robert-sjoblom/pg-migration-lint/commit/144e4fca538a985d4bce815f5ab610b7b8c2f6d1))
* **catalog:** track expression index column references for DROP/RENAME ([5ad8663](https://github.com/robert-sjoblom/pg-migration-lint/commit/5ad86630def98fec6a0bcb9e5a5e00805bc2a5d8))

## [2.8.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.7.0...v2.8.0) (2026-02-23)


### Features

* **catalog:** track partial and expression indexes in index pipeline ([dd89ce0](https://github.com/robert-sjoblom/pg-migration-lint/commit/dd89ce05532e766f0b016f1e4a0b73e32027b32b))

## [2.7.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.6.0...v2.7.0) (2026-02-20)


### Features

* **docs:** add GitHub Pages site and link SonarQube descriptions to docs ([1eb2458](https://github.com/robert-sjoblom/pg-migration-lint/commit/1eb2458753b9dcacbe618725b30bfabcb78508d9))

## [2.6.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.5.1...v2.6.0) (2026-02-19)


### Features

* **rules:** implement PGM018 — CLUSTER on existing table ([d5c66db](https://github.com/robert-sjoblom/pg-migration-lint/commit/d5c66dbb780ce61d8f80a56252daff70f40c364d))


### Bug Fixes

* **input:** warn when update-sql fails (duplication) ([0f009f5](https://github.com/robert-sjoblom/pg-migration-lint/commit/0f009f53d1745bc36be0d7c954e8368396a38585))
* **main:** CREATE TABLE IF NOT EXISTS no-op should not mask existing-table rules ([8c110c2](https://github.com/robert-sjoblom/pg-migration-lint/commit/8c110c24452589c91d490e973fba8155dfc7758f))

## [2.5.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.5.0...v2.5.1) (2026-02-19)


### Bug Fixes

* **input:** tighten down-migration filename detection to suffix-based matching ([68f8286](https://github.com/robert-sjoblom/pg-migration-lint/commit/68f82860c6b59fcaf7dd2e2dd6aa5a4b25be4301))

## [2.5.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.4.0...v2.5.0) (2026-02-18)


### Features

* **rules:** add PGM301, PGM302, PGM303, PGM506 — DML-in-migration and UNLOGGED TABLE rules ([4bca1a6](https://github.com/robert-sjoblom/pg-migration-lint/commit/4bca1a661a006fe47245b344f5ff4886177228fb))

## [2.4.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.3.0...v2.4.0) (2026-02-18)


### Features

* **rules:** add PGM203 + PGM204 — TRUNCATE TABLE rules ([4c06336](https://github.com/robert-sjoblom/pg-migration-lint/commit/4c06336c2ceb179207a819a678ce3a078e62b16a))
* **rules:** add PGM403 — CREATE TABLE IF NOT EXISTS for already-existing table ([ed1ce17](https://github.com/robert-sjoblom/pg-migration-lint/commit/ed1ce179969c75050631a99f9059d724d2bef881))


### Bug Fixes

* **bridge:** resolve XML line numbers for Liquibase changesets ([310f828](https://github.com/robert-sjoblom/pg-migration-lint/commit/310f828b9b2f6666eb3a8e7bd7bc4e897871e215))

## [2.3.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.2.2...v2.3.0) (2026-02-18)


### Features

* **rules:** add PGM202 — DROP TABLE CASCADE on existing table ([fd75c6e](https://github.com/robert-sjoblom/pg-migration-lint/commit/fd75c6ee397dc6d80a79a0e04a71178346fae7a5))

## [2.2.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.2.1...v2.2.2) (2026-02-18)


### Bug Fixes

* reorganize rule IDs into coherent numeric ranges [coverage] ([634f14f](https://github.com/robert-sjoblom/pg-migration-lint/commit/634f14f493f034ce95f9cd43d1316956b998059c))

## [2.2.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.2.0...v2.2.1) (2026-02-17)


### Bug Fixes

* **catalog:** skip CREATE TABLE/INDEX IF NOT EXISTS when target exists ([4ef83be](https://github.com/robert-sjoblom/pg-migration-lint/commit/4ef83be95f83466200b65bfea7564bba1546e91b))

## [2.2.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.1.0...v2.2.0) (2026-02-17)


### Features

* **rules:** implement PGM023 — missing IF NOT EXISTS on CREATE TABLE / CREATE INDEX ([23c7686](https://github.com/robert-sjoblom/pg-migration-lint/commit/23c7686592d0f3b8fb5932ea5d19d0483102b847))

## [2.1.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.0.1...v2.1.0) (2026-02-17)


### Features

* **rules:** implement PGM008 — missing IF EXISTS on DROP TABLE / DROP INDEX ([9f33031](https://github.com/robert-sjoblom/pg-migration-lint/commit/9f33031143e7c3a2225434988bb4895aa0ebd8f0))

## [2.0.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.0.0...v2.0.1) (2026-02-17)


### Bug Fixes

* **catalog:** resolve index columns into constraints created via USING INDEX ([4b20ad9](https://github.com/robert-sjoblom/pg-migration-lint/commit/4b20ad911f962425d23fff1f55e0959e4878433a))
* **rules:** rewrite PGM012/PGM021 to check USING INDEX instead of catalog index existence ([4f912ff](https://github.com/robert-sjoblom/pg-migration-lint/commit/4f912ff7fdca045eb919081bebecdfe4b0aa1f2e))

## [2.0.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.6...v2.0.0) (2026-02-17)


### ⚠ BREAKING CHANGES

* replace string-based rule IDs with strongly-typed RuleId enum
* SonarQube JSON output structure changed. Issues no longer carry engineId, severity, or type fields — these now live on rule definitions. Requires SonarQube 10.3+.

### Features

* upgrade SonarQube output to 10.3+ Generic Issue Import format ([5d768d9](https://github.com/robert-sjoblom/pg-migration-lint/commit/5d768d916c79f540877d1778c8baff54cf956cbe))


### Bug Fixes

* remove INSTA_UPDATE=always build layer that masked snapshot failures ([6d1f259](https://github.com/robert-sjoblom/pg-migration-lint/commit/6d1f2591e2d6b627e8cae949d3da649c2b2cfb3d))


### Code Refactoring

* replace string-based rule IDs with strongly-typed RuleId enum ([66e7d76](https://github.com/robert-sjoblom/pg-migration-lint/commit/66e7d76f6c12bce1f42c2ad6ad85546988e94c49))

## [1.9.6](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.5...v1.9.6) (2026-02-16)


### Bug Fixes

* resolve config paths relative to config file, not CWD ([97ce30b](https://github.com/robert-sjoblom/pg-migration-lint/commit/97ce30bc1514f74108a7b8e0750de63900e12a22))

## [1.9.5](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.4...v1.9.5) (2026-02-16)


### Bug Fixes

* PGM007 no longer fires for new tables ([0a65863](https://github.com/robert-sjoblom/pg-migration-lint/commit/0a6586370846400cf796be454e7e2ac6f9a69567))

## [1.9.4](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.3...v1.9.4) (2026-02-15)


### Bug Fixes

* add -DskipTests to release bridge build ([ffb7b5a](https://github.com/robert-sjoblom/pg-migration-lint/commit/ffb7b5a244380a323a33c847ef639b66b7e9e5f6))

## [1.9.3](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.2...v1.9.3) (2026-02-15)


### Bug Fixes

* replace unwrap() with let-else in apply_alter_table ([752e004](https://github.com/robert-sjoblom/pg-migration-lint/commit/752e0041c634defb020c361a152154242ad038fd))

## [1.9.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.1...v1.9.2) (2026-02-15)


### Bug Fixes

* replace unwrap() with let-else in apply_alter_table ([752e004](https://github.com/robert-sjoblom/pg-migration-lint/commit/752e0041c634defb020c361a152154242ad038fd))

## [1.9.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.0...v1.9.1) (2026-02-14)


### Bug Fixes

* **rules:** restore PGM013/014/015 scope to fire on any pre-existing table ([a080637](https://github.com/robert-sjoblom/pg-migration-lint/commit/a080637a26124dde1857e7e9d25ca3c7537c5d9f))

## [1.9.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.8.1...v1.9.0) (2026-02-14)


### Features

* **rules:** add PGM021 (ADD UNIQUE without USING INDEX) and PGM022 (DROP TABLE) ([45a7c7e](https://github.com/robert-sjoblom/pg-migration-lint/commit/45a7c7e37bd449e8975da3c4d880a255511fcd10))

## [1.8.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.8.0...v1.8.1) (2026-02-13)


### Bug Fixes

* **bridge:** skip changesets that fail SQL generation instead of aborting ([334299a](https://github.com/robert-sjoblom/pg-migration-lint/commit/334299a2ca8913c06e22417a7ec9ff0667ac2d86))

## [1.8.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.7.0...v1.8.0) (2026-02-12)


### Features

* **rules:** implement PGM016–PGM020 and PGM108 lint rules ([120e9c3](https://github.com/robert-sjoblom/pg-migration-lint/commit/120e9c3050a7c8cbd8026bec4708f70b368dfbae))

## [1.7.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.6.0...v1.7.0) (2026-02-12)


### Features

* **liquibase-xml:** support `references` shorthand on inline FK constraints ([a23e110](https://github.com/robert-sjoblom/pg-migration-lint/commit/a23e110503c9c8f0558c23f7e9c6bf44949a4404))


### Bug Fixes

* **bridge:** fix suppress warnings parser error in bridge runs due to relative path ([744f910](https://github.com/robert-sjoblom/pg-migration-lint/commit/744f910ee158a28ad6d9238c3f07c375ddcd13ce))

## [1.6.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.5.0...v1.6.0) (2026-02-12)


### Features

* **liquibase-xml:** extract inline FK constraints and map Liquibase types ([c8c9447](https://github.com/robert-sjoblom/pg-migration-lint/commit/c8c9447f059b2e9d38c29fda8703f002e3457598))

## [1.5.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.4.0...v1.5.0) (2026-02-12)


### Features

* **cli:** add --explain-config flag for built-in config reference ([c781454](https://github.com/robert-sjoblom/pg-migration-lint/commit/c7814549745c79e848fa675dd2382cb93922e612))
* **liquibase-xml:** add renameColumn, dropForeignKeyConstraint, dropPrimaryKey, dropUniqueConstraint, renameTable change types ([82dc036](https://github.com/robert-sjoblom/pg-migration-lint/commit/82dc036ace7753c274d01b603e42f1b0cb552ac5))


### Bug Fixes

* **pgm013,pgm015:** show constraint shape instead of '&lt;unnamed&gt;' for unnamed constraints ([a50f51f](https://github.com/robert-sjoblom/pg-migration-lint/commit/a50f51f5a3ebdd7a9bfd859f98a90677d0625bd8))

## [1.4.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.3.0...v1.4.0) (2026-02-12)


### Features

* **liquibase-xml:** add 5 change types, identifier quoting, run_in_transaction config ([44a843b](https://github.com/robert-sjoblom/pg-migration-lint/commit/44a843b454ee528a3895c74a2a04d93ac56b3ced))

## [1.3.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.2.2...v1.3.0) (2026-02-11)


### Features

* post-evaluation improvements (display names, config suppression, changed-files ([0b37adb](https://github.com/robert-sjoblom/pg-migration-lint/commit/0b37adb80f2349815ad44b61c540e32e7b9e57fb))

## [1.2.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.2.1...v1.2.2) (2026-02-11)


### Bug Fixes

* **liquibase:** skip duplicate includes and support formatted SQL ([6f7c415](https://github.com/robert-sjoblom/pg-migration-lint/commit/6f7c415be907b6c749ccc50e648e8616d2496b96))

## [1.2.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.2.0...v1.2.1) (2026-02-11)


### Bug Fixes

* **liquibase:** resolve XML includes relative to classpath root ([1fee1ae](https://github.com/robert-sjoblom/pg-migration-lint/commit/1fee1ae9ab84503e74354d97c33b50c9172172e1))

## [1.2.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.1.0...v1.2.0) (2026-02-11)


### Features

* **rules:** add PGM013 — DROP COLUMN silently removes unique constraint ([c1c9bd8](https://github.com/robert-sjoblom/pg-migration-lint/commit/c1c9bd8981a9d2a25146c5bcba79dd70bffd6c95))
* **rules:** add PGM014 — DROP COLUMN silently removes primary key ([0ce1364](https://github.com/robert-sjoblom/pg-migration-lint/commit/0ce136463d89aaeb2cda1aefa081e2e3ccc001e9))
* **rules:** add PGM015 — DROP COLUMN silently removes foreign key ([8ff1d90](https://github.com/robert-sjoblom/pg-migration-lint/commit/8ff1d900819be73bc2235a121cf832e6cdfd436a))
* schema-aware catalog with configurable default_schema ([4c79fec](https://github.com/robert-sjoblom/pg-migration-lint/commit/4c79fecab8c03d1b251da57b4a74b4ceb25da4f9))


### Bug Fixes

* **catalog:** remove_column now cleans up constraints ([33c7728](https://github.com/robert-sjoblom/pg-migration-lint/commit/33c77287bd549ad584c7df54a7e3aa78ccb582ef))

## [1.1.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.0.1...v1.1.0) (2026-02-11)


### Features

* **suppress:** warn on unknown rule IDs in suppression comments ([3227f89](https://github.com/robert-sjoblom/pg-migration-lint/commit/3227f894691bcae5b85d047b6ad904e8b76755f7))


### Bug Fixes

* **cli:** include blocker in --fail-on error message ([d823337](https://github.com/robert-sjoblom/pg-migration-lint/commit/d8233374674189c4536eb836f43c9ad638b2410e))
* **config:** validate fail_on at config load time ([ae90504](https://github.com/robert-sjoblom/pg-migration-lint/commit/ae90504008ec061291cfd2cbe61e752aec915bfb))
* **liquibase:** validate required XML attributes before generating SQL ([75d3605](https://github.com/robert-sjoblom/pg-migration-lint/commit/75d3605ca1f73e7f998c9a4c9639cbcb5471fe7d))
* **parser:** handle smallserial type as serial variant ([a120aea](https://github.com/robert-sjoblom/pg-migration-lint/commit/a120aea7c86bfcfe58d260471c65a6ea03156d13))
* **PGM002:** include index and table name in finding message ([ece37d7](https://github.com/robert-sjoblom/pg-migration-lint/commit/ece37d7f56b16ee28b7c1015f7872cfdfce4af26))
* **PGM009:** treat numeric(P) as equivalent to numeric(P, 0) ([2f612b2](https://github.com/robert-sjoblom/pg-migration-lint/commit/2f612b2908a3bd24bf9fa3bada20d3065ca1d96b))


### Performance Improvements

* **catalog:** O(1) index-to-table lookup via reverse map ([63f37fa](https://github.com/robert-sjoblom/pg-migration-lint/commit/63f37fa1ad2c5c1c6ff9c761d21c1a6d42b9a570))

## [1.0.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.0.0...v1.0.1) (2026-02-10)


### Bug Fixes

* **catalog:** track PK implicit index for FK covering-index checks ([f255336](https://github.com/robert-sjoblom/pg-migration-lint/commit/f2553362b6f327f91d82b4a0a1e6da0c48c591b1))
* **cli:** validate --fail-on severity and improve changed-file matching ([ecd0ae1](https://github.com/robert-sjoblom/pg-migration-lint/commit/ecd0ae1ea4576942cdd047c83a88f6e17f8f688f))
* **liquibase:** report errors for missing required XML attributes ([ecd0ae1](https://github.com/robert-sjoblom/pg-migration-lint/commit/ecd0ae1ea4576942cdd047c83a88f6e17f8f688f))
* **parser:** propagate inline constraints on ALTER TABLE ADD COLUMN ([73ce0ef](https://github.com/robert-sjoblom/pg-migration-lint/commit/73ce0ef6a954043b190d7422e6f1cfe781045662))
* **sarif:** use crate version, correct URL, and rule descriptions ([927d625](https://github.com/robert-sjoblom/pg-migration-lint/commit/927d6251f30ceabb98c55f12be27b49b0401208a))

## 1.0.0 — 2026-02-10

Initial release of pg-migration-lint.

### Features

- **16 lint rules** for PostgreSQL migration safety:
  - **PGM001**: `CREATE INDEX` on existing table missing `CONCURRENTLY`
  - **PGM002**: `DROP INDEX` on existing table missing `CONCURRENTLY`
  - **PGM003**: Foreign key without covering index
  - **PGM004**: Table without primary key
  - **PGM005**: Adding unique constraint without pre-existing unique index
  - **PGM006**: `CONCURRENTLY` used inside a transaction
  - **PGM007**: Volatile default expression (forces table rewrite)
  - **PGM008**: Down migration severity cap (all findings reduced to INFO)
  - **PGM009**: `ALTER COLUMN TYPE` causing table rewrite
  - **PGM010**: `ADD COLUMN NOT NULL` without default on existing table
  - **PGM011**: `DROP COLUMN` on existing table
  - **PGM012**: `ADD PRIMARY KEY` without prior `UNIQUE` constraint
  - **PGM101**: `timestamp` without time zone (use `timestamptz`)
  - **PGM102**: `timestamp(0)` / `timestamptz(0)` precision truncation
  - **PGM103**: `char(n)` type (use `text` or `varchar`)
  - **PGM104**: `money` type (use `numeric`)
  - **PGM105**: `serial` / `bigserial` (use identity columns)

- **Three output formats**: SARIF (GitHub Code Scanning), SonarQube Generic Issue Import, human-readable text
- **Inline suppression**: `-- pgm-lint:suppress PGM001` and `-- pgm-lint:suppress-file PGM001` comments in SQL; `<!-- pgm-lint:suppress ... -->` in Liquibase XML
- **Changed-file filtering**: `--changed-files` and `--changed-files-from` for CI incremental linting
- **Liquibase support**: Three-tier loading (bridge JAR, update-sql, XML fallback parser)
- **go-migrate support**: Detects `.up.sql` / `.down.sql` naming convention
- **Single-pass catalog replay**: Builds table state incrementally, lints only changed files
- **CLI**: `--explain PGM001` for detailed rule documentation, `--fail-on` severity threshold, `--format` override, `--version`
- **Configuration**: TOML config file with migration paths, output formats, severity thresholds, Liquibase settings
