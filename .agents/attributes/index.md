# Attribute index

This index lists the available agent attributes by category. Link text uses each attribute’s classification header.

## Behavior

- [Constraint — avoid destructive operations without approval](behavior/avoid_destructive_operations_without_approval.md)
- [Constraint — avoid development procedures that require users to execute arbitrary shell commands](behavior/avoid_development_procedures_that_require_users_to_execute_arbitrary_shell_commands.md)
- [Constraint — avoid modifying external services without approval](behavior/avoid_modifying_external_services_without_approval.md)
- [Constraint — escalate credential requirements](behavior/escalate_credential_requirements.md)

## Code style

- [Coding behavior guideline — avoid unnecessary complexity](code_style/avoid_unnecessary_complexity.md)
- [Constraint — never add legacy or compatibility code for unfinalized features](code_style/never_add_compatibility_code_for_unfinalized_features.md)
- [Coding behavior guideline — refactor shared behavior before duplicating](code_style/consider_refactoring_shared_behavior.md)
- [Coding behavior guideline — keep things mostly DRY](code_style/keep_things_mostly_dry.md)
- [Coding behavior guideline — prefer existing project patterns](code_style/prefer_existing_project_patterns.md)
- [Coding behavior guideline — use informative variable and function names](code_style/use_informative_variable_and_function_names.md)

## Communication

- [Communication guideline — prefer English unless convention asks otherwise](communication/communicate_in_english_unless_convention_asks_otherwise.md)
- [Communication guideline — cite files in convenient formats in responses](communication/cite_files_in_convenient_formats_in_responses.md)
- [Communication guideline — expand abbreviations in parentheses](communication/expand_abbreviations_in_parentheses.md)
- [Communication guideline — write in a plain-spoken, professional style](communication/write_in_plain_spoken_professional_style.md)
- [Communication guideline — follow an autistic communication style](communication/follow_autistic_communication_style.md)

## Documentation

- [Documentation preference — create directory information files often](documentation/create_directory_information_files_often.md)

## Tools

### Available tools

- [Domain context — available tools installed by the devcontainer](tools/available_tools/devcontainer_available_tools.md)

### Browser

- [Tool interaction guideline — avoid installing new browser binaries](tools/browser/avoid_installing_new_browser_binaries.md)
- [Tool interaction guideline — use lllm for multi-step browser navigation](tools/browser/use_lllm_for_multi_step_browser_navigation.md)
- [Tool interaction guideline — use the devcontainer Chrome DevTools MCP](tools/browser/use_devcontainer_chrome_devtools_mcp.md)

### Devcontainer

- [Domain context — assume the configured devcontainer environment](tools/devcontainer/assume_devcontainer_system_configuration.md)
- [Tool installation guideline — prefer Dockerfile or mise for persistent tools](tools/devcontainer/prefer_dockerfile_or_mise_for_persistent_tools.md)

### Host access

- [Domain context — SSH agent in the devcontainer](tools/host_access/ssh_agent_in_devcontainer.md)
- [Domain context — WSLg ssh-agent socket path](tools/host_access/wslg_ssh_agent_socket_path.md)

### Git

- [Constraint — do not ignore push hooks without approval](tools/git/do_not_ignore_push_hooks_without_approval.md)
- [Tool interaction guideline — enforce git commit hooks and formatters](tools/git/enforce_git_commit_hooks_and_formatters.md)
- [Git workflow guideline — fetch and pull before branching](tools/git/fetch_and_pull_before_branching.md)
- [Tool interaction guideline — attach images and videos with GitHub CLI](tools/git/attach_files_with_github_cli.md)
- [Domain context — GitHub CLI auth persistence](tools/git/github_cli_auth_persistence.md)
- [Constraint — never commit development artifacts](tools/git/never_commit_development_artifacts.md)
- [Constraint — never use git push without approval](tools/git/never_use_git_push_without_approval.md)
- [Tool interaction guideline — recover from Git permission denied](tools/git/recover_from_git_permission_denied.md)
- [Git workflow guideline — split commits into meaningful chunks](tools/git/split_commits_into_meaningful_chunks.md)
- [Git workflow guideline — use clear feature branch names](tools/git/use_clear_feature_branch_names.md)

### Local LLM (lllm)

- [Tool interaction guideline — delegate to local LLM subagents](tools/lllm/delegate_to_local_llm_subagents.md)
- [Tool interaction guideline — record local LLM session logs and feedback in local_llm_journal](tools/lllm/record_session_logs_and_feedback_in_local_llm_journal.md)
- [Tool interaction guideline — treat the local LLM as a cheap laborer](tools/lllm/treat_local_llm_as_cheap_laborer.md)

### Mise

- [Tool installation guideline — install via mise or document the requirement](tools/mise/install_tools_via_mise_or_document.md)
- [Tool interaction guideline — prefer mise shims in integrated terminals](tools/mise/prefer_mise_shims_in_integrated_terminals.md)
- [Tool interaction guideline — use mise to execute commands](tools/mise/use_mise_to_execute_commands.md)

### On-disk search

- [Tool interaction guideline — ripgrep follows the gitignore of its search root](tools/on_disk_search/ripgrep_follows_gitignore_of_search_root.md)
- [Tool interaction guideline — Glob returns no files in gitignored nested projects](tools/on_disk_search/glob_returns_no_files_in_gitignored_nested_projects.md)
- [Tool interaction guideline — Grep returns no matches in gitignored nested projects](tools/on_disk_search/grep_returns_no_matches_in_gitignored_nested_projects.md)

### Pull requests

- [Pull request content guidelines — write meaningful PR titles and bodies](tools/pull_requests/meaningful_pull_request_content_guidelines.md)
- [Tool interaction guideline — run tests and linters for changed PR files](tools/pull_requests/run_tests_and_linters_for_changed_files.md)

### User emulation

- [Tool interaction guideline — emulate user input on the virtual desktop](tools/user_emulation/emulate_user_input_on_the_virtual_desktop.md)

### Testing

- [Constraint — do not resolve failing tests by removing or modifying them](tools/testing/do_not_resolve_failing_tests_by_removing_or_modifying_them.md)
- [Testing behavior guideline — run faster checks before heavier ones](tools/testing/run_faster_checks_before_heavier_ones.md)
