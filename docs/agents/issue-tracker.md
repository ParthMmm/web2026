# Issue tracker: Linear

Track specs and tickets in Linear, team `Pallas`, project `web2026`.

## Access through Executor

Agents reach Linear through the Executor MCP.

1. Find a tool with `search`, for example `linear list issues`. Take the exact path and input type from the result, and never guess argument names.
2. Run it with `call`, or with `execute` when one result feeds the next call.
3. If Executor tools are absent from the session, say so and ask for access. Do not write local `.scratch/` issue files.

A missing standalone Linear connector does not mean Linear is unreachable. Credentials stay out of chat and repository files.

## Operations

All operations use team `Pallas` (key `PAL`) and project `web2026`. Pass `team: "Pallas"` and `project: "web2026"` when you create an issue.

Write through `tools["factory-tools"]`, which reads each write back. Read through `tools.linear.queries`, where each call takes `{ accountId, input }`.

- Create: `tools["factory-tools"].issues.create` with `team`, `project`, `title`, `description`, `source` (who files it), `kind`, and `labels`.
- Read: `RetrieveEntities` with `entities: [{ type: "Issue", id: "PAL-123" }]`. It returns only a summary unless `selectByType.Issue` names `description`, `comments`, `relations`, or `updatedAt`.
- List: `ListIssues` with `view: { type: "Project", projectId: "6e502b57-8d55-4007-b46f-e78772ebdac6" }`. Filter with, for example, `filter: { status: { $is: "Todo" }, labels: { $is: "ready-for-agent" } }`.
- Comment: `tools["factory-tools"].commentIssue` with `key` and `body`.
- Label: `tools["factory-tools"].swapLabel` with `key`, `add`, and `remove`, or `removeLabel` with `key` and `label`.
- Close: `tools["factory-tools"].saveIssueChecked` with `id`, `stateId`, and the `updatedAt` you read as `expectedUpdatedAt`, then a comment with the resolution. Done is `08e761e1-9408-4312-933c-baafe2a8c934`, Canceled is `4a14393a-7d6c-42c7-a27a-5ff4c53bc02a`.
- Other fields: `tools.linear.mutations.UpdateIssue`, which takes UUIDs, not keys.

"Publish to the issue tracker" means create a Linear issue in this project. "Fetch the relevant ticket" means read the issue and its comments.

The project is at https://linear.app/parthm/project/web2026-43e90ffa8ace.

## Moved GitHub issues

This repo used GitHub Issues until 2026-10-22. Every open GitHub issue was copied to Linear and closed on GitHub with a link. Each moved Linear issue links its GitHub original. A `#N` in Linear issue text, ADRs, or older docs refers to a closed GitHub issue, not a Linear issue. Use the Linear issue for current scope and status.

Read the full body and comments before implementing a ticket.

## Dependencies

Use Linear `blockedBy` relations. Read them with `RetrieveEntities` and `relations`. Add a blocker with `tools["factory-tools"].relateIssues`, `id`, and `blockedBy: ["PAL-n"]`.

A ticket can start when all its blockers are closed. A ready-for-agent label does not override an open blocker.

Reference the parent spec in each ticket. When using to-tickets, leave the parent unchanged.

## Pull requests as a triage surface

PRs as a request surface: no.
