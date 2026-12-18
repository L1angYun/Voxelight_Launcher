// SPDX-License-Identifier: GPL-3.0-only
export function environmentValue(environment: NodeJS.ProcessEnv, name: string): string | undefined;
export function windowsPowerShellPath(environment?: NodeJS.ProcessEnv): string;
export function windowsPowerShellEnvironment(environment?: NodeJS.ProcessEnv): NodeJS.ProcessEnv;
