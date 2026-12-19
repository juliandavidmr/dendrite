# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0](https://github.com/juliandavidmr/dendrite/releases/tag/v0.1.0) - 2026-12-19

### Added

- feat/live interfaces ([#1](https://github.com/juliandavidmr/dendrite/pull/1))
- *(storage,desktop)* persist proactive AI analysis cache in SQLite
- *(domain,ai,ui)* add InlineCalcKind semantics and compact inline pills
- *(ui)* show live loading state in stale AI inline annotation pills
- *(ai)* compile proactive inline calculations into live desktop pills
- *(ai,desktop)* wire proactive debounced AI view deduction
- *(eval,desktop)* infer natural-language calculations and add inline formula inspector
- *(desktop)* refine settings tabs, dropdown selectors, icons, and layout
- *(desktop)* add embedded SVG icons and inline calculation annotations
- *(desktop)* redesign UI with Garden theme and calm editorial layout
- *(desktop)* run note blocks and merge encrypted sync bundles
- *(desktop)* build Dendrite notes MVP
- define the MVP notes domain contract
- add Phase 0 reactive notes Rust spike

### Fixed

- *(ai)* isolate Codex CLI runs and surface proactive AI errors
- support trailing prose currencies and add AI CLI timeout/cancel
- *(desktop)* refine layout, full-bleed editor, inline annotations, and navbar AI controls

### Other

- *(desktop,ai)* debounce SQLite saves, speed up CLI flags, and add reasoning effort selector
- *(desktop)* update provider model catalogs to latest verified lists
