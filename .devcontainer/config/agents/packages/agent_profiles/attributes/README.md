# Attributes for agents

These files are atomic human/AI reference guidelines for building custom `agents.md` profiles. They are **not** read or parsed by any configuration script.

See the [attribute index](index.md) for all available attributes organized by category.

## How to use

### Method 1: Build a custom `agents.md` with an AI agent (recommended)

Ask your AI agent to interview you and build `/workspaces/agents.md` from these attributes and your preferred tools, MCP (Model Context Protocol) servers, and skills. When `use_agents_package: true` activates `build_customized_agent_profile_from_attributes` (included in `super_projects_default`), you can invoke the on-demand `build-customized-agent-profile-from-attributes` skill directly.

Or copy-paste selected attribute files and ask your agent to combine them into `/workspaces/agents.md` alongside notes about the tools you have enabled.

### Method 2: Edit an existing copied profile

When `copy_agent_profile_to_workspace: true` in `feature_config.yaml`, container startup copies the profile selected in `.devcontainer/config/agents/target_package.config.yaml` (`agent_profile:`, overridable by an active package's `agents.md` / `agent_profile:` or by gitignored `target_package.config.override.yaml`) to `/workspaces/agents.md` only if `/workspaces/agents.md` does not already exist. Once present, `/workspaces/agents.md` is never overwritten, so edit it freely.

### Method 3: Use the attributes directly in your prompts

Paste or cite individual attribute files in a prompt when you want a one-off behavior rule.

## Creating attributes

### Writing guidelines

- Name the file from the attribute’s subject (snake_case), not from a vague umbrella term.
- Use an H1 of the form `# <classification> — <specific subject>` so the header alone characterizes the attribute.
- Prefer these classifications: constraint, coding behavior guideline, testing behavior guideline, git workflow guideline, tool interaction guideline, tool installation guideline, communication guideline, documentation preference, pull request content guidelines, domain context, profile composition.
- Keep each attribute atomic: it should express one behavior, decision rule, or closely related set of actions.
- Include the conditions under which the attribute applies. Avoid absolute language such as “always” or “never” unless there are genuinely no exceptions.
- Prefer project-specific facts and concrete commands, paths, or examples over vague advice, but avoid details likely to become stale.
- Use precise language to avoid instructions that could be interpreted in multiple ways.

### Suggested attribute structure

```markdown
# <classification> — <specific subject>

<description of the attribute>
```

#### Simple examples

`avoid_unnecessary_complexity.md`
```markdown
# Coding behavior guideline — avoid unnecessary complexity

Avoid unnecessary complexity.
```

`use_informative_variable_and_function_names.md`
```markdown
# Coding behavior guideline — use informative variable and function names

Use informative variable and function names. Do not omit important context just to make names shorter.
```

`enforce_git_commit_hooks_and_formatters.md`
```markdown
# Tool interaction guideline — enforce git commit hooks and formatters

 Never skip commit hooks without explicit approval. Ensure relevant formatters and linters run for modified files before a commit is made.
```

#### Complex example

`meaningful_pull_request_content_guidelines.md`
```markdown
# Pull request content guidelines — write meaningful PR titles and bodies

Adhere to project guidelines for pull requests. Start by referencing the project's pull request template if available. In general a pull request body should contain the following sections:

- Requirement/background that the pull request addresses.
- Description of the changes made in the pull request.
- Important technical choices, decisions, and remaining concerns.
- Tested behavior and results.

Writing guidelines:

- Use language consistent with product terminology and include code names when relevant. It is okay to reference one concept with multiple names-- use parenthesis around the alternate name(s). example: "... home page (ホームページ | `root_page`) ..."
- Avoid internal jargon and abbreviations.
- Avoid “Replay” or “foundation” language with no product meaning. (fluff)
- Group the body by reviewer concern (contract/API, read model, shared architecture, fixtures, UI wiring, regressions, tests) rather than by commit order.
- State each acceptance criterion in full. Do not refer to bare IDs or internal identifiers in the PR.
- When editing an existing PR, fetch the current body first and preserve hosted screenshots, attachment URLs, and required template headings.
- Treat commit lists, diagrams, full AC sets, multiple screenshots, and payload dumps as optional. Include only what helps this review; keep the richer detail to a local report.
- Avoid reference to local files or processes.

Title naming guidelines:

- Ensure the title clearly conveys the entirity of the pull request.
```