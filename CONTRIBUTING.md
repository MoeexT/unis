# Contributing

Thanks for your interest in unis. Before submitting, read [docs/scope.md](docs/scope.md) and [docs/wont-do.md](docs/wont-do.md).

## Reporting issues and proposing ideas

- One Issue covers one problem or request, using the repository's Issue forms.
- Search existing Issues before proposing a feature and confirm it is not listed in [docs/wont-do.md](docs/wont-do.md).
- Bug reports should include reproduction steps, expected results, Windows version and build number, unis version, installation type (portable/installed), and architecture.
- Check logs for user names, personal paths, and credentials before sharing; report security issues privately via GitHub security advisories instead of public Issues.

## Pull requests

- External pull requests are not accepted before 1.0; please use Issues for feedback and suggestions. Maintainer changes follow the requirements below.
- For larger changes (new features, architecture adjustments, new dependencies), open an Issue to discuss direction first.
- One PR handles one thing; describe the change, motivation, approach, impact, and validation record.
- Interface changes must include real running screenshots with theme, window size, and scale noted; include a recording or frame sequence for interactions or animations.
- Behavior changes need tests plus updated documentation and a `changes/` entry.
- When AI assistance is used, mention the model name and version in the description.
- Commit messages follow Conventional Commits; see [docs/releasing.md](docs/releasing.md) for the format and release process.

## Development

Environment, commands, test strategy, and validation levels are in [docs/development.md](docs/development.md) and [AGENTS.md](AGENTS.md).

## License

The project is licensed under the [GNU Affero General Public License v3.0 only](LICENSE) (AGPL-3.0-only). Contributions are licensed under the same terms.
