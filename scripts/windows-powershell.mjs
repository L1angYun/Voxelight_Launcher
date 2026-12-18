// SPDX-License-Identifier: GPL-3.0-only
import { win32 } from "node:path";

/** The value of an environment variable, matched case-insensitively as Windows does. */
export function environmentValue(environment, name) {
  const key = Object.keys(environment).find(candidate => candidate.toLowerCase() === name.toLowerCase());
  return key === undefined ? undefined : environment[key];
}

/** The Windows PowerShell 5.1 executable for `environment`. */
export function windowsPowerShellPath(environment = process.env) {
  const systemRoot = environmentValue(environment, "SystemRoot")
    || environmentValue(environment, "windir")
    || "C:\\Windows";
  return win32.join(systemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
}

/**
 * The environment for a Windows PowerShell 5.1 child process.
 *
 * PowerShell 7 adds its own module folders ahead of the Windows PowerShell
 * ones in PSModulePath. A child powershell.exe that inherits that value cannot
 * autoload its own modules (Get-Acl fails with CouldNotAutoloadMatchingModule).
 * Without PSModulePath, Windows PowerShell rebuilds its default from the
 * registry.
 */
export function windowsPowerShellEnvironment(environment = process.env) {
  const result = {};
  for (const [name, value] of Object.entries(environment)) {
    if (value !== undefined && name.toLowerCase() !== "psmodulepath") result[name] = value;
  }
  return result;
}
