# Changelog

All notable changes to **Voxelight Launcher** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows [Semantic Versioning 2.0.0](https://semver.org/):

- `MAJOR.MINOR.PATCH` — Stable release (`v0.7.0`, `v1.0.0`), distributed via the in-app stable auto-updater.
- `MAJOR.MINOR.PATCH-(alpha|beta|rc).N` — Pre-release (`v0.7.0-beta.1`, `v0.7.0-rc.1`), published as a GitHub/Gitee Pre-release and offered on the **Beta** channel.

## [Unreleased]

## 0.8.0-beta.8

### Added

- Paste up to four images into Lumen with Ctrl+V. Preview or remove them before sending, or send just the text if your model cannot read images. Chats with images are saved on this device until you clear or close the conversation or reset the launcher. Very long chats keep all images and the most recent text.

### Changed

- **Roll back several updates at once.** Mods, resource packs and shaders updated together now share one history entry. Open it to see the items or roll back an individual update. Updates that share files can be rolled back together. If a file has changed since the update, the launcher names it and stops.

### Fixed

- You can choose Mods, resource packs or shaders while the Content tab is still scanning files.
- In smaller windows, Russian navigation buttons stay clickable and the instance Content search field keeps room for typing. Long names no longer crowd Quick Play, and the last-played time can wrap.
- Discover keeps the Filters heading visible in short English windows. Spanish sort and download labels and the Japanese Library sort label have more room.
- Selected Lumen chats, sign-in steps, help and purchase links, Quick Play, and Discover author names and download counts are easier to read.
- The dotted background now fades out behind page headings so the text is easier to read.
- Managed servers and the download queue no longer say the list is empty when it could not be loaded. The queue and saved servers also wait for a count before showing zero. You can refresh a failed server list.
- Recreating a removed Shared instance with the same name now keeps the new saves and mods separate even if the launcher closes before registration finishes.
- If two game folders give different instances the same ID, refreshing the library stops before mixing their files or settings. Deleting an ambiguous entry is blocked.
- If deletion of an older managed instance was interrupted after its files were removed, refreshing the library now clears the leftover entry once the drive is available.
- Cancelling a modpack update during preparation no longer leaves an extra full backup. Backups needed for recovery stay in place.
- After an interrupted backup, the next startup clears the unfinished archive to free disk space.
- Pausing or cancelling now works while backups and interrupted restores are being verified, including during checks of large files.
- Version-folder copies now appear in Downloads. You can pause or cancel a copy before it finishes.
- Refreshing a library spread across several game folders spends less time checking the same paths, especially on slower drives.
- Copies of older managed instances stay in the original game folder even when another folder is active.
- Copying shared worlds now stops if a world with the same name has different files. Both saves are kept, so you can choose which to play.
- Restoring a backup now checks the loader libraries the instance would use and warns you if the parent version no longer provides the right build.
- Opening a missing version folder no longer creates an empty folder that blocks restore recovery.
- Refreshing the library during a loader switch now keeps the correct loader settings whether the switch succeeds or rolls back.
- New named instances appear only when their profile and separate saves and mods folders are ready. An interrupted setup no longer leaves a half-created folder blocking the name.
- During restore or modpack update recovery, the launcher blocks deletion or replacement of a required parent version, even if the instance uses different capitalization for its name.
- If a resource update was interrupted, recover it before copying the instance or changing its game directory. Update history can now restore the instance’s own files even if you switched to Shared in an older version.
- Copying an instance stops if its game folder is unavailable, so a same-named instance in another folder keeps its files private.
- If a world folder starts with `.world-import-`, Retry now lets you edit the name so the imported world stays visible.
- You can cancel a world data pack import from Downloads. If any files need checking, you’ll see their names when you reopen that world’s data packs.
- World backups with large, repetitive files can now be imported again.
- If a local import fails, the launcher keeps files replaced by another app and lists anything you should check before trying again. Files that need checking no longer count as successful imports.
- When you undo a Modrinth update, the launcher checks which library versions the older mod requires or rules out. You can undo related updates together.
- Cancelling a batch before installation leaves all selected files unchanged. Once installation starts, Downloads shows the result even if you press Cancel.
- After restoring an instance backup, you can finish undoing the first mod installed into an empty folder. Importing a personal ZIP also lets you finish an interrupted Undo when you already had mods.
- Retrying a failed install now stops if the game folder changed or you created a new instance with the same name. If the original destination was never saved, choose it again to start a new install.
- Toggling a world data pack now keeps any ZIP or manifest that appears while the launcher waits for a file to unlock.
- Undo stops if the resource folder changes during its checks. If a file lock prevents the launcher from putting your files back, you can finish recovery after it unlocks.
- Clear history now removes interrupted tasks you already retried, along with local imports and Java installations that cannot be retried.
- Installing a modpack or loader no longer shows completion while its dependencies are still being installed.
- The Downloads window stays responsive while the launcher saves a pause or cancellation to disk.
- A late modpack icon no longer changes files during recovery. The Library shows the pack immediately and adds its icon when the download finishes.
- Pause and Cancel now work while the launcher copies cached modpack files and during the final check before an import finishes.
- Cancelling a shared pack preview now stops the file scan, even while it checks a large world.
- Cancelling a Minecraft installation now stops the final client file check or copy, even when the file is already installed.
- Imported packs stay visible in the Library when another instance still refers to a missing loader folder with the same name.
- If the launcher closes while replacing Java, it restores the previous runtime on the next start when the replacement is missing.
- Reinstalling OptiFine keeps the files other instances need, even if the installer produces different files for the same edition.
- Copies from other launchers avoid names still used by missing instances or loader folders. Downloads waits for the copy to finish before showing completion.
- An interrupted pack import no longer picks up shared worlds and mods from a missing instance with the same name.
- Installing a loader no longer replaces an imported pack’s version settings when their folder names match, even after you move the pack to another game folder.
- If Voxelight closes unexpectedly while starting a game or server, it checks for surviving processes before letting you start again.
- If Voxelight closed during server startup, a verified running server shows its process ID and can be stopped again.
- You can cancel a launch while Voxelight prepares its recovery files. Quick Play checks your world again afterward.
- When closing, Voxelight waits for a busy server console and retries a rejected stop command so the server can save its world.
- Bookmark saves check for changes from another program again just before replacing the multiplayer list.
- New servers appear only after their settings are ready. You can still retry an interrupted download.
- If the launcher cannot verify a server settings change before saving, the rejected settings no longer appear on refresh.
- You can close Voxelight and leave Minecraft running even after repeated Windows process status errors.
- Listing or stopping games stays responsive while Voxelight saves another game's playtime.
- Pausing or cancelling a server import now interrupts large file copies and folder scans, even for empty folders. Close the import dialog to edit and save another stopped server without losing your selection.
- Recreating an instance under the same name no longer gives it playtime from an earlier launch that was waiting to be saved.
- Closing Voxelight just after Minecraft starts now lets the launcher finish saving recent activity and log details.
- Switching game folders no longer shows another instance's log or crash report, even before your first launch.
- Converting an instance to a version folder keeps its logs and crash reports available.
- If the launcher window reloads before a queued launch starts, the abandoned reservation clears automatically after a few minutes.
- Starting a second game no longer removes Java error details while the first game is saving them.
- Stopping a server now gives its last console messages time to reach the log before a restart or launcher exit.
- The console warns you when messages cannot be saved. The warning stays visible after the server stops until saving works again.
- Failed multiplayer bookmark saves clean up temporary files and redundant backups.
- On slower starts, the Voxelight name now has time to appear before it falls into the Home screen.
- If saving a Lumen chat fails while a reply arrives, the next save keeps the question and answer together.
- When a model declines an image, Lumen offers to send just the text even if the service returned several answers out of order.
- Lumen waits to apply late replies while the launcher closes or hands off an update. If you stay in the launcher, the conversation resumes.
- Closing the launcher or installing an update waits for Lumen to finish saving images, even if a reply arrives while you decide whether to stop a Discover queue. If the save fails while you wait, the launcher stays open.
- If Discover can’t read a version for matching, you can retry or turn off matching. Earlier results stay inactive while a search is retried or after it fails.
- Discover checks CurseForge mods against available client files. Server packs and unavailable files no longer make a mod look compatible.
- On CurseForge, choose a game version before filtering mods by loader. Discover remembers your loader when you switch back to Modrinth.
- Discover now shows the game version and loader you filtered by on each result. Changing filters no longer makes a project look compatible with a different instance.
- Discover keeps the filters available when there’s no version to match. “Browse all mods” clears the search text, game version and loader, and the loader menu only offers mod loaders you can search for.
- Discover filters session favorites by game version and loader. Mods with missing loader information stay visible without a compatibility claim. You can sort favorites by downloads or name without changing the sort order for searches.
- Discover still offers the next page when CurseForge skips all the results on one page. Empty modpack searches no longer suggest removing filters that don’t apply.
- Update history lists every selected mod, including those installed as dependencies. Mods that changed together share one undo action.
- Update all allows compatible library upgrades in either order and checks for conflicts even when only one mod lists them. Rollback respects those conflicts too.
- If Windows blocks cleanup after an update, retry cleanup in Update history without reinstalling or undoing anything.
- Installing a launcher update waits for saves and pauses editing until the handoff succeeds or fails.
- Closing waits for server bookmarks, world backups and imports. If a save takes too long, the launcher stays open.
- When several games are running, closing the launcher waits for each game’s final log lines. You can try closing again after a temporary logging problem clears.
- Busy games write logs in batches. When a game crashes, the launcher waits for its final lines before showing the crash report.
- Copied crash logs say when output is incomplete and how many lines the launcher skipped. An open analysis refreshes when the game exits.
- Closing as a game ends preserves your last seconds of play time even if Windows temporarily locks the game record. A slow save no longer holds up another game’s logs.
- Recently played now updates when an instance passes the 14-day mark, even when no game is running.
- Spanish download history now distinguishes world backups from instance backups at a glance.
- Instance settings now distinguish removing an entry from deleting its files. The Russian menu makes that distinction too.
- If Windows file dropping is unavailable, the launcher no longer invites you to drop files.
- Restoring a hidden instance moves keyboard focus to a nearby Restore button or to Close.
- Closing one of two Lumen conversations returns keyboard focus to the remaining one.
- Menus with no available actions no longer stay open when you tab away.
- The default skin preview clears old downloaded game archives from its own cache after 30 days or when the cache exceeds 256 MiB.
- A successful session refresh no longer shows a sign-in warning if the library fails to reload.
- The Accounts character preview pauses when a game is running and you switch away from the launcher.
- Turning on Lite releases the character preview’s graphics resources even after you leave Home.
- Slow game logs can finish loading. Live checks pause while the launcher is hidden and resume when you return.
- Retry now repeats the failed world backup or import and lets you pick a file again. Other world actions wait until the current one finishes.
- Leaving Discover or closing the launcher asks before stopping the remaining installations, even if the queue is minimized.
- The Discover target stays fixed during installation. A game closing or a temporary profile lookup failure no longer interrupts the queue.
- Submitting an account form again while sign-in is in progress no longer restarts the request.
- Switching instances resets export choices, including permission to include assets you own.
- A server bookmark stays read-only while its name and address are being saved.
- A server command stays locked until its refresh finishes, even if you force-stop another server. A late response can no longer clear a newer command.
- Adding or importing a managed server asks before leaving unsaved settings behind. Late server lists no longer switch away from your draft.
- Shared reports and game and server logs sent to Lumen hide player names and IDs in standard identification messages and launch arguments.
- Lumen can explain your network check without sending your IP addresses, ports or connection links to the provider.
- Automatic Lumen crash checks leave out your instance name, notes, category, play history and Java installation paths when listing instances and runtimes.
- If download history changes while you confirm clearing it, the launcher keeps the entries and refreshes the list for you to review again.
- Ctrl+Enter in Lumen sends only the draft in the conversation you are using.
- Starting the same game again cancels its pending crash report. Opening the full log page then shows the new run without analyzing it again.
- A warning about a full disk or a file the game could not open while closing no longer hides the cause of a crash.
- Crash reports can name a missing mod when the loader lists it in a separate warning.
- Updates now wait briefly if another program is reading the launcher. If an update stops after the launcher closes, it reopens and tells you why.
- Closing the launcher no longer waits indefinitely for Windows to clear notifications.
- Closing the window now lets settings finish saving and asks what to do with unsaved changes. Crash reports that open during shutdown ignore clicks until the other controls are available again.
- The launcher stays open if it cannot save your play time or confirm that your servers have stopped.
- On Windows, you can now drag files from deeply nested folders into the launcher even when the path is 260 characters or longer.

## [0.8.0-beta.7] - 2026-12-25

### Changed

- **The crash report opens with the answer.** **Open crash report** on Home led to the log, where the analysis was one more button away. Now the analysis opens with it: the mod or file at fault, the loader's own advice and what to do. It opens once for each click, so coming back to the logs later shows only the log.
- **Crash analysis recognizes two more causes.** When a mod does not fit the installed Forge, NeoForge, Fabric Loader, Fabric API or another mod, the launcher names both sides. Before, it named only one, and not always the one that is behind. A mod packed inside another mod's file is now named when its changes to the game fail; before, no cause was shown.

### Fixed

- **A mod that failed while the game was closing is no longer blamed for the crash.** When the log held another error or a warning after the error that ended the game, crash analysis could name the later one.
- **A crash analysis no longer opens over the page you moved on to.** Its window could still appear when the answer came while the instance drawer was closing or another tab was opening.
- **The beta channel finds updates when Gitee limits a network.** Gitee answers only so many requests from everyone behind one address, and its link to the latest release leaves test versions out. With Gitee chosen as the update source, the beta channel could then only report an error. The launcher now reads Gitee's public release page instead and takes the newest version from there.

## [0.8.0-beta.6] - 2026-12-25

### Added

- **The launcher says what broke the game.** After a crash it names the mod, the file, the missing dependency or the Java argument at fault, and what to do about it. Home shows this right away. The instance's logs add the file and the loader's own advice. It needs neither Lumen nor a connection. Before, the logs page could only point to an area such as mods or memory. When the records show no cause, the launcher says so.
- **Crashes that leave nothing in the game's log are explained too.** A mistyped Java argument, a damaged mod under Forge or a crash inside the graphics driver often leaves no error there. The launcher now also reads what Java prints when a start fails and the crash file that Java writes (`hs_err_pid`).

### Changed

- **Lumen's automatic crash check keeps to the crash.** It sees only the instance that crashed and has 8 read-only tools instead of 23. It starts from what the launcher found, looks at the Minecraft versions that mods declare, and is told to blame memory only when the records say that memory ran out. Answers are shorter and come sooner: in our test after about 10 seconds instead of 20. If the launcher cannot tell which instance crashed, the check does not start. When a Java argument is at fault, Lumen and saved reports get its name but not a value that may hold a folder or a key. The launcher log notes how many tokens each answer used, when the service says so.

### Fixed

- **Small text is easier to read over the world.** Hints in search fields, counts, small headings and the unselected tabs on a dark page, and Quick Play and the empty Home in the light theme, could fall as low as 3.1:1 against a bright slope or dark ground behind them. The text is a small step stronger now, and search fields and tabs that stand on the world itself have a slightly darker ground.
- **The beta channel finds updates when GitHub limits a network.** GitHub answers 60 anonymous requests an hour for everyone behind one address, such as a school or an office. After that the beta channel could only report an error. It now reads the public list of releases, which has no such limit.
- **A large mods folder is read faster.** For every file inside a mod, the launcher also looked for that name on the disk. It no longer does. In our test the first look at a folder with 66 mods took 0.4 seconds instead of 4.5.
- **Menus, dialogs and buttons stay readable over any photo.** With a light picture as the background and little dimming, the smaller grey text in menus could fall to 2.5:1 against what showed through, and buttons, search fields and tabs on the page itself could vanish into it. A dark picture did the same in the light theme. The glass now takes as much tint as that text needs, and controls on the page have a ground of their own over a picture. Over the world nothing changes.

## [0.8.0-beta.5] - 2026-12-24

### Changed

- **Update history takes far less space.** Every update of mods, resource packs or shaders kept a full copy of the whole folder: 19 updates of a 71 MB mods folder took 1.1 GB. Only the files an update replaced are kept now, which is all that undoing it needs. History you already have shrinks after the next update in that folder. The newest 50 updates you can undo stay, and so does everything from the last 30 days. Update history also shows how much space it takes and can clear it.
- **Instance backups leave the update history out.** Backups are smaller. Restoring a backup or updating a modpack keeps the history of the instance.
- **The uninstaller asks about each kind of data.** "Delete the application data" also deleted all instance backups and the servers made in the launcher, with their worlds, and did not say so. There are now separate boxes for settings, accounts and caches, for all backups the launcher keeps, and for those servers. Each one starts unticked, and they no longer touch the folder field above them.

### Fixed

- **Saving server settings keeps what changed elsewhere.** When another program or the server itself had changed `server.properties`, saving in the launcher put the old values back. Only the settings you edited are written now, and the rest of the file stays as it is. If the same setting changed in both places, nothing is written and the launcher names the setting.
- **Server settings are saved as a whole.** If the launcher was closed by force in the middle of a save, the server could keep the new port with the old memory. The save is now finished the next time.
- **A data pack folder is deleted completely or not at all.** When one of its files was in use, the other files were already gone and the world kept a broken data pack.
- **Backups and copies no longer fill the drive.** Backing up an instance or a world, exporting, restoring a backup, copying an instance, importing a server and updating a modpack stop in time, and say how much space is needed.
- **The top bar fits small screens in every language.** On a 1366 x 768 screen at 150%, the instance picture covered part of the last label in English, Spanish and Russian.
- **The note under automatic crash diagnosis says what happens.** In Chinese it promised that a question waits in the input box while Lumen is busy. Lumen sends it once it is free, and closing Lumen before that cancels it. The note now says so in every language.
- **Deleting content leaves no empty folder behind.** When an antivirus scanner still had the deleted files open, an empty work folder could stay next to your mods until the next start. The launcher now waits for the scanner, and does the same when it finishes an interrupted delete.

## [0.8.0-beta.4] - 2026-12-24

### Added

- **The weather outside your window.** Choose Local weather on Home or under Settings, Appearance, and the animated world follows the real weather where you are. It uses the location from Windows, or a town you pick yourself. Nothing is requested until you choose it. The data comes from Open-Meteo, which gets a position rounded to about 10 km, and the name you type when you look up a town.
- **Six more kinds of weather.** Overcast, fog, heavy rain, thunderstorm, sleet and heavy snow join clear, clouds, light rain and snow. Clouds close into a deck, fog hides the far hills, and lightning is built from blocks. You can also choose any of them yourself.
- **Small things that come with local weather.** Home shows the temperature and tells you when rain or snow is about to start or end. The wind outside drives the clouds and the rain. With "Local daylight & instance tint" on, the ambient light follows the real sunrise and sunset. The weather icon shows a moon at night.

### Fixed

- **Settings rows are evenly spaced.** Check boxes brought their own padding, so the gap between two rows ranged from 12 to 56 pixels. Every row now keeps the same distance, and a note stays close to the setting it explains.
- **Settings no longer bring back an old value.** After a change made elsewhere, such as the weather on Home, the next change in Settings could undo it. Settings now saves only what you edited there.
- **Updating inside the launcher leaves no stray folder.** The launcher that opened after such an update, and the games started from it, missed one Windows variable until the next restart. Windows then kept about 1 MB of caches in a folder named `%SystemDrive%` next to the program. The setup removes that folder.

## [0.8.0-beta.3] - 2026-12-23

### Added

- **Switch conversations in Lumen.** Keep up to three conversations open during a launcher session. Each keeps its own draft, replies, approvals and diagnostic context. Different instances get separate crash checks. A trail of dots leads from the plus button to the welcome star in a new conversation.
- **Lumen can share the work.** On supported services, Lumen can ask a read-only subagent to investigate part of your question. Ask in your own words. When a subagent runs, you can see its progress and expand its findings in the conversation.
- **Change the weather from Home.** Choose a clear sky, clouds, rain or snow over the animated world, including over a custom wallpaper. A gust carries cloud shadows across the hills as rain gives way to snow. Switch again mid-transition and the weather changes course from where it is.
- **New sound effects.** Eight short sounds replace the single tone. They mark a game starting, returning or failing, a finished install, a change of scenery on the home page and a reply from Lumen, in time with what happens on screen. Sound stays off until you turn it on under Settings, Appearance.
- **Windows notifications.** When the launcher is in the background, Windows lets you know when downloads finish, a game fails to start or closes unexpectedly, or Lumen replies or needs approval. Click a silent notification to open the relevant page or conversation. Turn notifications off under Settings, Appearance.

### Changed

- **The launch gate and campfire are part of the world.** The gate rises block by block behind your character, lights up once the arch closes and leaves as rising sparks when the game takes over. A clean exit lights a campfire on the ground beside you. Both take the light and material of the scene around them.
- **Clouds and rain look better.** Clouds are layered banks that differ each time they drift in. Rain close to the camera falls in thin streaks instead of thick bars.
- **The launch steps are clearer.** The steps ahead are named in one line with the current one in front. A block for each step beside them fills up as it gets done, and a light runs along the blocks to the gate once everything is ready.
- **Deleting content shows what happens.** The row of a mod, resource pack or shader you delete dims at once and says "Deleting" while it waits. Then a light passes over it, the row breaks into its own pixels and the list closes up where you were. Lite fades it out, and reduced motion removes it directly.
- **Loader changes reuse a backup.** If the instance has not changed since its last backup, changing the loader no longer writes a second copy. The backup is checked first, and a damaged one is never reused.
- **Updates copy far fewer files.** The license texts of the components in the launcher are now installed as one file instead of more than 1,100. The update removes the old ones.
- **Lumen moves more smoothly.** A message you send travels from the message box into its place while the welcome text fades out. The conversation glides to new text, and the approval card and a subagent's details open and close gradually. Maximizing and restoring the window start gently, so you can follow where it goes.

### Fixed

- **Beta checks wait for a better answer.** If the first source reports an older version than one already seen, the other source gets its full timeout. A stable release on Gitee's latest link alone cannot confirm that the Beta channel is up to date.
- **Icons land once in the Discover queue.** The count changes immediately. Each icon joins the stack only after flying in from its project, even when adding several in quick succession.
- **Content checks stay with the instance.** Checking for updates no longer fills the download history, shows a zero-file download or adds to the toolbar count. Leaving the page stops a check that is still running. The download panels use a lighter frost with the same protection for text over photos.
- **Content keeps its columns.** Selecting Mods while the first file scan was still running could stack every field on a separate line. The list now stays aligned and the file drop hint fades in and out without flashing the whole window.
- **Lumen reveals replies gradually.** A trail of pixels follows new text as it fades from your accent colour to the regular text colour. Bold text holds its position as the closing marks arrive. The final words finish fading in when the reply ends, and a reply that arrives in one piece appears part by part too. Reduced motion skips the effect.
- **Diagnostics stay with the right launch.** Lumen ignores old entries in an appended game log, detects when the log has moved between pages and waits for an explicit end to a diagnosis before offering a repair.
- **Quick Play stays on target.** Keyboard and pointer selection agree, hidden server addresses stay hidden, and a repaired private client can be used if the public file is unreadable. Home identifies a different instance being prepared and keeps Quick Play available after a failed start.
- **Shortcut Help and search close smoothly.** Pressing Escape keeps the content in one column until the panel has faded away.
- **Lumen conversations switch cleanly.** The old text leaves before the new text arrives, so the two no longer show through each other. The message box keeps its frame in place.
- **Lumen keeps your conversation when the service has a problem.** A failed status check or a thinking level the service refuses used to close the window and lose the conversation and your draft. Both now stay, and one button switches to a level that works.
- **A refused reply gives your message back.** If the service's reply cannot be continued and a new conversation starts, your message returns to the message box instead of being left behind.
- **The launch title stays still.** Status changes on Home no longer shift the title, the instance selector and the hotbar by a few pixels.
- **The folder button on Home keeps its colour.** After you came back from another page it turned grey, as if it were disabled, and the panel around it lost its frosted glass. It also flashed grey for a moment at startup.
- **The last page you choose is the one that opens.** Going back to a page right after leaving it could be ignored while the other page was still loading.
- **Backups accept blank files.** A large file that holds almost nothing but zeros, as a power cut can leave behind, made the whole backup fail, and changing the loader failed with it. Such files are now backed up and restored like any other.
- **Lumen stays at the latest message.** Opening or closing a conversation tab no longer cuts off the last line or shows the "Jump to latest" button by mistake.
- **Lumen's glass stays frosted while its window opens and closes.** The world behind it no longer shows through sharply during the fade.

## [0.8.0-beta.2] - 2026-12-21

### Added

- **Queue several projects in Discover.** Pick mods, shaders and resource packs from Modrinth and CurseForge for one instance. Review compatible files, direct requirements and conflicts between selected projects, then confirm once. Finished items leave the queue so you can retry the rest.
- **A short introduction to 0.8.** If you finished the previous setup, the launcher shows what changed and how to use Quick Play. You can skip it. Earlier releases, including the first 0.8 beta, only recorded whether setup was complete, so those profiles also see the introduction once.
- **Weather on Home.** Cloud shadows drift across the ridges. Choose clear skies, light rain or snow in Settings under Appearance. Rain splashes on the terrain, and snow drifts in the wind. Weather pauses during launch and stays off in Lite, with reduced motion or with a custom background.
- **Quick Play on Home.** Open a recent world or start the game with a saved server from the current instance. Hover over a row or reach it with the keyboard to preview it. Worlds must match the game version and support direct launch. Servers appear after you start the game with them from Multiplayer.
- **Ask Lumen to help with a crash.** For a diagnosed mod, Java or memory issue on the selected instance, Help me fix it drafts a request you can edit. You decide whether to send it. Automatic diagnosis stays read-only.
- **Voxelight in the debug overlay.** Game versions that display the version type can now show Voxelight on F3. The game version and loader keep their names.
- **Lumen shows replies as they arrive.** With a streaming chat service, you can start reading before the answer is complete. Lumen waits for complete tool calls before acting. Services that return a single response still show the answer all at once.
- **Home shows each step of a game launch.** Follow version checks, files, Java, the game environment, sign-in and startup above the instance picker. Offline accounts skip sign-in. If preparation fails, the failed step stays visible with a suggestion for what to check. Cancelling returns to the usual instance details.

### Changed

- **Backups are on the instance overview.** Open Backup and restore next to the other instance actions. Pick a backup by local time, size and version, then confirm the restore. The list identifies automatic backups made before a loader change.
- **Lumen’s star follows the conversation.** In Full effects, the star unfolds as Lumen opens, flies to the first reply and returns when you clear the conversation. Lights circle the input while you wait and fade when the first words appear.
- **A light travels from the launch steps to the gate.** In Full effects, the light follows the current step and arcs from the last icon to the island. The gate builds up from the ground in your accent colour and closes smoothly. The distant hills flip higher again when you switch instances.
- **Home effects follow the world material.** In Full effects, a pulse travels to the next launch step. Distant hills and the launch gate keep their dots in the lattice world and their blocks in the solid world. When you leave the game, a few warm sparks settle on the island. The northern lights follow your accent colour.
- **Shortcut help and backups keep the focus on the action.** The F1 light wave follows the edges and keycaps, leaving the text clear. Lighter copies rise behind the world icon during a backup.

### Fixed

- **Crash diagnosis keeps the exception chain.** Lumen receives the full redacted report when it fits. For larger reports it gets the beginning, likely causes and ending, and can request more pages of the report or log. A working OpenGL backend in the system details no longer turns an unrelated mod failure into a graphics diagnosis.
- **Game launch progress stays on track.** The button, steps and background now follow the whole launch. Finishing a batch of files no longer reads as 100% or opens the gate early. File and byte counts still appear below the button. Its colour draws in smoothly on click, and stage labels finish fading before the next one appears.

## [0.8.0-beta.1] - 2026-12-20

The first 0.8.0 beta adds motion to Home, world backups and shortcut help. Choose the Beta update channel to try it.

### Added

- **A gate on the home island.** In Full effects, launching a game from Home builds a gate behind your character. The light folds in as the game starts. When the last game exits normally and its instance is still on screen, sparks settle into a small campfire. Stopping a game or a crash skips the fire.
- **Keyboard shortcuts light up in order.** Open shortcut help with F1 to see a wave travel from the title to the visible keys. Moving focus or scrolling ends it. These effects respect reduced motion.
- **The hills turn as you switch instances.** Pick a different instance on Home to send a wave of turning blocks across the distant hills. Your character stays in place. In the lattice world, the instance symbol follows the wave.
- **World backups show which save is being copied.** After you choose where to save the backup, layers rise behind that world's icon. They fold back together when the backup succeeds.
- **Northern lights in Scenic view.** With Full effects and ambient light following local time, open Scenic view between 8 pm and 5 am to see ribbons of light and an occasional shooting star over the mountains.

### Fixed

- **The update dialog has one scrollbar.** Long release notes now fit the space below the download progress. You can scroll to the end while the progress and Cancel button stay in view.

## [0.7.4] - 2026-12-21

This stable update improves crash diagnosis, keeps launch progress moving forward and fixes scrolling in the update window.

### Fixed

- **Crash diagnosis keeps the exception chain.** Lumen can read a complete redacted report when it fits and request more pages of longer reports and logs. Listing OpenGL in the system details no longer turns a mod failure into a graphics diagnosis. When a game appends to the previous log, diagnosis and the log viewer skip entries from the previous launch.
- **Launch progress stays on track.** The percentage follows the whole launch as file counters reset. A new attempt starts fresh.
- **The update dialog has one scrollbar.** Long release notes fit below the download progress, with the Cancel button still in view.

## [0.7.3] - 2026-12-20

Voxelight now backs up supported standalone instances before updating Fabric in place. It also remembers the last instance you selected and gives Lumen more room when maximized.

### Fixed
- **Setup follows the launcher theme.** The close button, warnings and progress indicators now use the launcher's theme colours. Locked paths and disabled options are easier to read during an upgrade.
- **The latency panel matches the server list before a query.** With full effects enabled, it now has the same frosted background as the list. The chart stays transparent once you check a server.
- **Fabric can be updated in place on supported standalone instances.** Settings and Lumen now back up the instance before updating the Fabric libraries and JVM flags. The local game JAR, other arguments and mods stay in place. Official versions, shared profiles and unrecognized layouts remain protected.
- **The launcher remembers your selection.** Reopening the launcher restores the instance or game version you last selected, even if you never launched it. A removed selection falls back to the available library.
- **Maximizing Lumen gives the conversation more room.** The transcript and input now widen together on large screens and return to their original width when restored.
- **Lumen explains blocked loader changes.** The step now shows a translated explanation. When a provider sends tool requests as plain text, Lumen reports the problem without displaying the raw instructions or running them.
- **Instance details keep their frosted look over custom wallpapers.** With full effects enabled, the panel lets more colour through on calm backgrounds and keeps a stronger tint when text needs it.

## [0.7.2] - 2026-12-20

Lumen can update mods in batches, and the Content tab checks for updates when you open it.

### Fixed
- **Lumen can update mods in batches.** When the model requested updates for 17 mods in a single reply, Lumen reported an incomplete conversation and ended the chat. Lumen now runs up to 16 tool calls per reply. For replies with 17 to 32 calls, it asks the model to retry the remaining calls in the next round. The steps explain why a call did not run in the language of the interface.
- **Maximizing and restoring Lumen is smoother.** The dialog no longer lays out the conversation on every frame. The welcome screen stays centered, and a long conversation scrolled to the bottom stays on the latest message.
- **Content updates are easier to find.** Opening an instance's Content tab checks for updates automatically, except when the PC is offline or the instance is running. The tab reuses results for five minutes if the files are unchanged. You can check manually, then update individual files or all available updates at once. The tab also flags manual downloads and incomplete checks.
- **Switching filters on the Content tab is smoother.** Switching between All, Mods, Resource packs and Shaders could leave a blank panel, move rows abruptly or leave gaps before new rows appeared. The old list now fades out and the new one arrives row by row, just as on Discover. Column headings stay in place. On the full instance page, the Content panel now uses the same frosted glass as the other panels.

## [0.7.1] - 2026-12-19

A fix release after 0.7.0. Most of it fixes what turned up once 0.7.0 was out; Lumen can also fill the window and update mods, and the other pages use more of a large screen.

### Security
- **Vite 8.3.8.** Vite, which only builds the launcher and serves it while it is being developed, is updated from 8.3.5 for GHSA-p4f5-76q4-ffq7: a development server opened to the network could run code sent to it. The launcher you install does not contain Vite, and its own development server listens only on this PC.

### Added
- **Lumen can fill the window.** A button beside Close grows Lumen to the whole window and back, gliding between the two sizes. The conversation keeps its reading width in the middle, so lines do not run across a wide screen, and Lumen keeps that size when you close it and open it again.
- **Lumen checks for mod updates and applies them.** Asked which mods could be updated, Lumen had no way to look and said it could not tell. It can now check an instance's mods, resource packs or shader packs against Modrinth and CurseForge, says plainly when a source could not be checked instead of reporting no updates, and updates one after you approve it, while the game is stopped. The approval names the version or file that will be installed, checked against the mod already in the instance, and says so when it could not be confirmed. Each update goes into the resource history and can be rolled back.

### Changed
- **Home keeps its composition in a large window.** Maximized or full screen on a large display, the title, the panel and the hotbar kept their default size while the world behind them grew, so they looked small and far apart. Home now shows the default window's composition, larger, scaled to the room under the window bar. Windows no larger than the default keep their own sizes.
- **The other pages use more of a large window.** Above a 1920-wide window, the library, Discover, Multiplayer, Settings and Downloads kept a 1280-wide column with wide empty margins beside it. The column now grows with the window, up to 1600, so the library shows four cards to a row on a large display.
- **Automatic memory gives every game at least 4 GB.** An unmodded game got 2 GB and a modded one 3 to 4 GB, which is too little for today's versions. Every game now gets at least 4 GB, and packs with more than 80 mods still get 5, 6 or 8 GB as before. Little free memory at launch can still hold a big pack back, but no longer below 4 GB. Only a PC with less than 6 GB in total gets less, so that Windows keeps 2 GB.

### Fixed
- **Automatic memory for settings that never chose otherwise.** Settings from before automatic memory were read as manual 4096 MB, a default nobody picked, so every game got 4096 MB whatever its version or mods. Those untouched settings now switch to automatic once. A manual amount or a minimum you set yourself stays as it is.
- **Lumen's memory advice fits the game you ask about.** Asked about memory without a particular instance, Lumen got the recommendation for an unmodded game and could offer it for a modded pack. It is now told what that number is for and what the manual amount is, and looks up the instance's own figures when the question is about one. When the mods folder or the system memory cannot be read, Lumen and Settings say that the launch uses the manual amount instead of showing a recommendation.
- **Closing Lumen keeps the conversation.** Closing Lumen ended the conversation and stopped an answer that was still being written. Now an answer goes on while Lumen is closed, and opening it again shows the answer and continues the same conversation. Clear still starts over, and it also stops an answer that is being written. After 30 minutes without a message a conversation starts over on its own, with the earlier messages still shown above.
- **Lumen's approvals last as long as the conversation.** A change waiting for your approval, or an answer waiting to be tried again, stopped working after 5 minutes although Lumen kept showing it for 29. It now stays usable for 30 minutes, and the 5 minutes Lumen has for each turn count only while it works.
- **Right-click no longer opens the browser's menu.** Right-clicking anywhere in the launcher or in Setup showed the web view's own menu, with Back, Refresh, Save as and Print. It no longer appears. Text fields keep the menu with Cut, Copy and Paste, and selected text keeps Copy when you right-click the text itself.
- **The edge light that follows the pointer reaches every side.** The light on a glass edge only turned part of the way toward the pointer, so the bottom right of a card or panel never lit. It now follows the pointer all the way around, and when the pointer passes the far corner it turns the short way instead of swinging back across.
- **No sideways scroll bar in the command palette.** At 150% display scale the highlight of the selected row reached a third of a pixel past the list, and a nearly useless horizontal scroll bar appeared under it. The list now has room for the highlight.
- **An install that takes a while no longer runs twice.** After a long download, a modpack or a game version could install a second time and show up twice in the Library. It now installs once, and the Library shows the new instance as soon as the install finishes.
- **Lumen's answers show their formatting.** Bold text, tables, numbered lists, code blocks and dividers in an answer showed their Markdown marks, such as `**` and rows of `|`. They are now laid out as text, a table and a list, a wide table, a code block or a long word stays inside the answer's column and a table scrolls in its own frame, text that is both bold and italic shows as such, and a line break in an answer stays a line break. What you type is shown exactly as written.
- **The update window shows the release notes on every route.** When GitHub's hourly limit or Gitee's refusal sent the update check to a release's `update.json`, the window offered the update without notes, because that file had none. From this release on, `update.json` carries the notes. When both sources answer with the same version, the notes come from whichever has them, and notes longer than the window takes end at a whole line instead of in the middle of a sentence, with room for 48,000 characters instead of 12,000. A source whose notes are blank no longer hides the other's.
- **Voxelight Setup says when it cannot start, and lets you try again.** If Setup could not read its own state, it stayed on its loading screen. It now says so, with Retry and Close.
- **Setup never installs to a folder it did not check.** When the check of a newly typed folder failed, Continue still used the folder checked before. A folder now counts as unchecked from the moment you type it, and a failed check says so and keeps Continue off.
- **Setup's license window says when the license text cannot be read.** It showed a short stand-in text instead. It now says the text could not be loaded, links the license on gnu.org, and can read it again.
- **Launch in Setup starts the launcher once.** Pressing it twice quickly could start two launchers.
- **Lumen's button in the top bar has its mark in the middle.** An empty label beside the mark pushed it 4 pixels to the left. Buttons that show only an icon no longer keep that label.
- **The hotbar's name tip moves with the pointer.** Moving from one game to the next, the tip glides over to the new game instead of closing and opening again, and it fades out when the pointer leaves the hotbar.
- **The game picker on Home dims while a launch prepares.** It could not be opened then, but it looked as if it could.
- **The hotbar stays while a launch prepares.** It left the screen for the whole preparation and came back once the game ran. It now stays where it is, dimmed like the game picker beside it, and a press or a number key does nothing until the preparation ends.
- **Home fits a small screen at high display scale.** On a 1280 x 720 screen at 150% or a 1600 x 900 screen at 200%, the launcher opens smaller than its usual minimum, and the title of the selected game went up under the window bar. The title, the launch panel and the hotbar now close up to fit, and in the smallest windows the panel leaves out its first line, which repeats the version the version picker names.
- **The line under Launch no longer goes blank as a launch starts.** From the press until the launch's first figures, often a second or more, the line stood empty. It keeps what it said until those figures arrive, and then fades over to them. The line also fades instead of cutting when a game ends or the launcher starts a game again by itself, and a launch cancelled before its first figures leaves the line as it was.
- **A running game's line says Java once.** The line under a running game repeated the Java version shown just above it. It now shows only the memory.
- **The folder button on Home has no dark ring.** Glass buttons that do not change shape drew their edge line twice as thick as the others, so the round folder button beside Launch wore a heavy dark ring. Every glass control now has the same thin edge.
- **The ring of dots stays on the pointer.** It sprang after the pointer and trailed a quick move by up to 90 pixels, and it was left behind when the pointer left the window. It now moves with the pointer, and its dots still gather from a control's corners as before.
- **The ring of dots takes the accent colour from Windows.** When the accent comes from Windows and Windows' colour arrived after the launcher opened, the ring kept the default blue, and it flashed blue each time the pointer left a control. It now changes with the accent. When you pick another accent, or change it in Windows while the launcher is open, the ring fades to the new colour with the rest of the launcher instead of keeping the old one.
- **The background world answers the pointer across Home.** Only a narrow strip between the panel and the character woke the world. Everywhere outside the title, the panel and the character now counts.
- **Pressing Launch no longer makes the world stutter.** Download progress redrew the window up to 60 times a second, and the press itself wrote to disk on the window's own thread. Progress now redraws it at most 10 times a second, and that write happens in the background.
- **The world keeps moving while a game runs.** Once the game started, the world behind Home stood still. It now drifts on slowly, and rests only while the launcher is minimized or in the background.
- **A launch from another page leaves the world behind it calm.** Starting a game from the library or another page turned the whole ground behind the page into a wall of dark blocks that stayed while the game ran, and the camera pushed in behind the page. The crystals now grow only around the island on Home: the other pages keep their quiet field of dots through a launch, and going back to Home grows the crystals in around the running game.
- **The game opens in front of the launcher.** Its window opened behind the launcher. Started from the launcher, it now comes to the front, also when it opens late or the game replaces its first window, unless you switched to another program in the meantime.
- **The launch progress reaches 100%.** The download went from 89% straight to starting the game, and its byte count stayed on. The bar now fills to 100% and holds a moment, the label changes with a fade, and the byte count leaves with its stage. A launch that has to download Java no longer drops from 100% back to 0% for it, and Home names the Java stage.
- **The download mark in the top bar clears.** After a launch had finished downloading, the badge and its underline stayed. They now go when the download ends, and the underline fades out as it goes.
- **The character comes to rest smoothly.** After a frame that came late, it could snap from walking to standing in one step. It now always eases to a stop.
- **The world grows into a launch without a jump.** While the launcher did not yet know how much there was to download, the crystal around the character shrank to its feet and then jumped back out in one frame, and the glowing ring came on at full brightness at once. The crystal now grows out from the island without a jump, the ring brightens and fades away gradually, and the highlight on the ground fades out instead of vanishing when the pointer leaves it or a game starts. Cancelling a launch fades the ring out where it was instead of moving it back to the island in one frame. With reduced motion, the still picture behind Home cross-fades to the next one instead of cutting, also when the theme or accent colour changes, and never fades in a picture from before motion was last turned on.
- **Old modpack downloads are cleared away.** Every modpack file the launcher downloaded stayed in its cache for good. When the launcher starts, it now removes cached packs unused for 30 days and keeps the cache under 1 GB, oldest first. A pack that was used recently counts as new again.
- **Java the launcher downloaded is cleared away once nothing needs it.** Each Java runtime the launcher downloaded, about 100 MB, stayed for good, even when no game needed it any more or a newer one had replaced it. When the launcher starts, it now removes one that no game, server or loader installer has used for 30 days, unless an installed version, an instance in its own folder or a server still needs that Java, or a setting chose it. When it cannot tell which Java a version needs, it keeps them all. Java you installed yourself is never touched, nothing is removed while automatic Java download is off, and the 30 days start with this update.
- **A card a search drops fades where it stood.** When a search in the library dropped a card that was still gliding after an earlier search, or still rising into a list that had just opened, the card jumped to its final place, up to a few hundred pixels away, and faded there. A card that had not fully appeared yet showed at full strength before it faded. It now fades out where it was, from how it looked.
- **Library cards glide however busy the launcher is.** When a search moved cards while the launcher was busy for a moment, a card could jump straight to its new place instead of gliding. A card still rising into a list that had just opened jumped to its new place at once. Cards now glide from where they were, and a slow moment slows the glide down instead of skipping it. A card that a search brings back while it is still fading glides on from where it was.
- **The Library tab lights up when a finished download lands.** While the launcher was busy, the Library tab could light up before the download completion flight had set off, or not at all. It now lights up as the flight arrives, or at once when you open another page while the flight is on its way.
- **A loader version that is no longer offered says so.** When the Fabric, Quilt, Forge or NeoForge version you chose was not available from its official source, for example because it was withdrawn after the version list was loaded, installing it ended in a generic unexpected error. It now names the loader, its version and the game version, whether the version is gone from the list or only its files are, and asks you to choose another version.
- **A download that fails says so.** When a file of a modpack, a mod or the game itself could not be downloaded, for example because the server refused it, the notice said an unexpected error had happened, and outside Chinese the download queue only said the task had failed. Both now say that a file could not be downloaded, with the server's HTTP status or the file's name when the launcher knows it.
- **Version folders are judged the way a launch judges them.** A copy of a version that the launcher made for you could be marked unreadable after a rescan and then refused at launch. A stray Fabric file in an official version folder could make modpack updates and resource searches treat a plain game as Fabric. Installing a Forge older than 1.13 could be refused because of a version whose name the installer never writes. Refreshing the library also reads each version once instead of again while it holds the library, so a refresh with a hundred versions takes about a quarter less time.
- **A server that could not be stopped is not forgotten.** When ending a server's process after a failed start did not work, the launcher dropped its record while the process still ran. It now keeps the record and says the stop failed. A server whose exit cannot be read shows an error instead of stopped, and Stop works while the launcher waits for a server to exit.
- **Sign-ins hold up better.** When Microsoft renewed a sign-in and a later step of the renewal failed, the launcher kept the old renewal token, which Microsoft had already replaced, so the account had to sign in again. It now saves the new token first. A sign-in or key saved while an install holds the launcher waits its turn instead of failing.
- **Archives and backups are checked more closely.** Modpack archives in the ZIP64 format are checked before unpacking, like other archives. A world backup checks how large its archive would unpack, and a failed one leaves no half-written file. The launcher keeps the last 3 backups of a server list instead of one for every change. Two spellings of one game folder, such as through a link, count as the same folder, and a preset imported while settings were being saved no longer undoes either change.

## [0.7.0] - 2026-12-18

The first stable release. Since rc.4, a patched lwjgl.dll ends the start crash of Minecraft 1.14 to 1.21.x on some PCs, Lumen picks from a list of AI services and keeps several profiles, and the launcher has a new icon and a new welcome setup. A full review of the code and the interface before the release led to the fixes below.

### Added
- **A patched lwjgl.dll keeps Minecraft 1.14 to 1.21.x from crashing at start on some PCs.** For the affected LWJGL versions only, the launcher uses its own build of that one file with a minimal fix; the game and its own files stay unchanged. The build is unofficial and not made by LWJGL or Mojang. **Settings → Java** explains it and turns it off, the first start that uses it says so, and the game log and the crash diagnosis name the file and its SHA-256. If an instance fails to load it, that instance goes back to the original file.
- **Lumen opens from the top bar.** Once Lumen is set up, a button with its star sits beside the search on every page and grows in when it first appears. Ctrl+Shift+K opens Lumen as before.
- **Versions show the icon another launcher gave them.** When you have not picked an icon for a version here, its card shows the one PCL keeps in the version folder (`PCL/Logo.png`) or an `icon.png` next to the version, as HMCL uses. The launcher only reads these files. Small pixel icons stay sharp, and pictures with a transparent outline keep their shape.
- **Lumen's settings start from a list of AI services.** Pick DeepSeek, Qwen, Kimi, Zhipu GLM, Doubao, Xiaomi MiMo, MiniMax, StepFun, Baidu Qianfan, OpenAI, Anthropic, Gemini, xAI, Mistral AI, SiliconFlow, OpenRouter, Ollama or LM Studio, grouped into model makers, model platforms and programs on this computer (Chinese readers see the services from China first in each group), and the API format and address are filled in, with an example model where the service has a usual one. **Custom** still takes any address.
- **Coding and token plans.** Qwen, Kimi, Zhipu GLM, Doubao, Xiaomi MiMo, StepFun and Baidu Qianfan sell a plan beside their pay-as-you-go API, on an address of its own. Lumen's settings offer a choice between the two for these services and say which one draws on the plan; a call to the ordinary address is billed by use even when you have a plan. The address field now shows the address in use, where it used to be an empty field marked optional.
- **The model field lists the service's models.** Once the key for the address is saved, the launcher asks the service which models it offers. Pick one from the list or type any name; when the service sends no list, the page says why.
- **Test connection** asks the service for its models, sends up to two small chat requests and says whether the address, the key and the model work, and how long the reply took. When something is wrong it says what in plain words (the key was refused, the balance is used up, the model name is unknown, the address has no AI API, the model cannot use tools, the connection timed out). A failed reply in Lumen's chat names the same reasons.
- **Lumen keeps several profiles.** Settings lists them with their service, model and any thinking level other than Auto, and marks the one Lumen uses; you can add, duplicate (without the key), rename and delete them, and switch between them from the top of Lumen’s chat, which then starts a new conversation. Each profile offers only the thinking levels its model takes, and Auto says which level it means. The connection test lists reaching the service, the thinking setting, reasoning in the reply and the tool round trip on separate lines, and offers Auto when only Auto works. When the service refuses the saved level in a chat, Lumen offers Auto for that conversation without changing the profile.
- **Lumen shows how long it thought.** A quiet row above an answer gives the thinking time and tokens when the service reports them, and opening it shows the reasoning while the conversation lasts. The first question after a crash diagnosis is marked as continuing from it, and when a conversation reaches Lumen’s limit the chat says so and your next message starts a new one.
- **Lumen can hand a check to a sub-agent.** On services where Lumen can hold it to its limits, a question that needs a separate look, such as which versions are installed and how much memory is free, can go to a sub-agent that may only read. While it works, the line beside Lumen's dots says what it is checking. Its report sits under that step: what it found and from which tool, what it could not find, and its own steps, closed until you open them. In a long conversation Lumen condenses earlier steps to stay within its limits, and a line in the chat marks where and opens to the record it kept.
- **Adding an offline account points to the Minecraft store.** Until a Microsoft account is in the list, the offline method and the welcome setup say that servers which check accounts need a bought copy of Java Edition and a Microsoft sign-in, and links to minecraft.net.

### Changed
- **A new app icon.** The green cube on a dark tile gave way to a freestanding blue cube with a warm white top, mostly flat with a gentle shading on each face, in the style of the Windows 11 app icons. The taskbar, the Start menu, the desktop and the installer each get a drawing made for their size, so the small icons stay sharp on light and dark taskbars, also at 125% and 150% display scaling.
- **Test builds check for test updates by default.** For example, `0.7.0-rc.4` can now find `0.7.0-rc.5` and the final `0.7.0`. Once you install the stable release, you get only stable updates unless you choose **Beta** in **Settings → About**.
- **The welcome setup is new.** A bar across the top of the card shows the five steps, fills as you go and takes you back to any step you have already seen. Theme and world scene are picture cards. You can sign in with Microsoft or an Authlib server without leaving the setup, Java, memory and the network are checked in one list with a mark for each, and the Lumen step names the services it works with and how to open it. When nothing is installed yet, the last step offers to install a first version. The boxes on the card take the colour of the glass around them instead of a dark plate.
- **Selected items and control tracks take the colour around them.** The chosen item in segmented controls, side lists, the Library rail and drop-down lists is now a lifted chip with a lit top edge instead of a flat grey block. Inside a panel, a segmented control's track and a nested card are a lighter layer of the panel's glass instead of an opaque plate, so they match every accent and ambient colour. Reading areas such as Lumen's conversation, the setup's boxes, the version list, the drop zone for modpacks, the game log and the update notes are a smoky layer of the glass instead of a near-black plate: the frosted scene still shows, calmer, and the text keeps its contrast. High contrast keeps the solid look.
- **Lumen checks whether the service actually handles a tool result.** The connection test uses a harmless sample tool. If a service refuses a selected thinking setting, the test can try once on Auto without changing the saved choice.
- **Lumen keeps a conversation in memory until you close or clear it, or leave it unused for 30 minutes.** A question sent after that stays in the box, to send again in a new conversation. A different profile, model, service address or key starts a fresh conversation. Retrying an answer after a tool ran asks for the answer only.
- **Lumen carries your current setup into a profile named Lumen.** It keeps the model and exact service address, including a coding plan address. Each profile has its own encrypted key. A service running on this computer receives no key.
- **Lumen's chat has a new look.** Lumen's answers sit beside its star instead of in cards, and only what you send is a bubble. While Lumen works, three of its dots rise in turn beside the word "Thinking". The message field holds Clear, a reminder that Enter sends and Shift+Enter starts a new line, and Send, and the dialog's title carries Lumen's mark.
- **Download progress draws its dots into the bar.** The dots used to drift across the empty part of the groove on their own. Now they appear just ahead of the bar's end, speed up as they come closer, stretch into fine threads that turn from grey to the accent colour, and disappear into the end of the bar with a short glint. A faster download sends more of them. A late report can no longer pull the bar back; it starts again from the beginning only for a new or restarted download. With reduced effects fewer, round dots arrive; with reduced motion the bar stands alone.
- **Every language reads more naturally.** About 1,500 strings in all seven languages were reviewed against the words players and other launchers use. Chinese now says Microsoft account, 外置登录 for Authlib and 前置 for a required mod, Traditional Chinese says 模組包, 資料夾 and 外觀, Japanese says ダウンロードソース, and English uses American spelling, typographic quotes and a non-breaking space between a number and its unit. Buttons name what they do, such as Sign in with Microsoft and Check for updates.
- **Boxes grow and shrink to their new content.** Dialogs, the top bar's small panels and its slider, the main button of the create dialog, the lists on the Downloads page, sections that open and close, notifications, the hotbar and the dock's status line take a few frames to reach a new size instead of jumping, and what appears fades in. A box whose size stays the same is left alone, so typing never clips a field's focus ring.
- **Lumen starts from the cause the launcher already found.** When Lumen opens by itself after the known LWJGL crash at start, or after the patched lwjgl.dll seems to have failed to load, it is told that cause, and whether the instance goes back to the original file.
- **The Home character walks while a game launches.** It used to break into a sprint as the game started. Once the game is running, the character comes to rest so the game keeps the graphics card, and it walks again for the next launch. Walking and running now share one gait modelled on Minecraft's own: the stride grows from standing and winds down when it stops, and a change of pace carries on from the pose on screen instead of freezing it. The cape lifts with speed and settles after a stop.
- Home no longer shows a caption under the default character.
- **Region names follow official usage in every language**, for example "the Chinese mainland" in English. A local proxy the launcher detects is listed by its address and port only.

### Fixed
- **DeepSeek can follow a second question after using tools.** Lumen keeps the reasoning returned with each tool call and the final answer for the next turn. Provider error messages no longer expose private response text.
- **Modded versions crash far less often right after the start.** On PCs with a virus scanner that checks new files, about two starts in a hundred ended before the window opened, most often with Sodium. The launcher unpacked the game's libraries into a new folder for every start, and LWJGL, which the game draws with, can crash while Windows is still loading such a new file. The launcher now keeps the unpacked libraries of each version and replaces only a file that changed. The first start after installing or updating a game still unpacks them once. In our tests, 2 of 250 starts still crashed this way, down from 5 of 136. If this happens to a start made in the launcher, the launcher tries once more by itself with the same instance and account, as long as the game ended within a minute, before its window opened, and you did not switch the instance, change its settings or start something else in the meantime. Otherwise, if you cancel that second start, or if it fails too, Home shows the crash and offers **Start again**. Starts that Lumen or MCP make are not repeated.
- **The window opens inside the screen.** On a small screen or at a high display scale, such as 1080p at 125% or 150%, the launcher opened larger than the space above the taskbar, which then covered the lowest part of the window, including the buttons of the welcome setup. It now opens at most as large as that space, and its smallest size follows.
- **The title bar works during the welcome setup.** The setup covered the whole window, so you could not move, minimize or close it until you had finished or skipped. Its window buttons now stay in reach, and the bar still drags the window.
- **The new icon shows right after an update.** Windows kept the old icon on the desktop until it rebuilt its icon store. The installer now asks for that at the end.
- **The uninstaller and the classic installer no longer ask for a language.** Both first opened a language box in English. They now follow the display language of Windows: Chinese on a Chinese system, English on any other. The classic installer is the one that opens when WebView2 is missing.
- **A loader installer that fails says why in plain words.** When the official Forge, NeoForge or OptiFine installer stopped with an error or ran past its time limit, the launcher showed only an exit code and pointed to its log. It now says that this is most often a download that broke off or a slow network, and the task can be retried from Downloads.
- **Paths you pick are stored as you see them.** The Java of an instance, the background image and some imported or exported files were stored and shown with `\\?\` in front of the drive letter. They are stored plainly now, and paths saved by an earlier version are cleaned when the launcher opens.
- **Waiting for an install says so.** Switching game folders, removing or deleting an instance, or changing its isolation while an install or launch preparation was running only said that something went wrong. It now says to wait for it to finish and try again, in every language.
- **An update or restore that was stopped right after it swapped the folders no longer leaves a full copy of the instance behind.** If the launcher was closed at that moment, the old copy stayed in `.voxelight-staging` for good, often several gigabytes. At the next start the launcher now removes it, but only when the new copy is exactly what the update or restore put there and the backup holds everything else of the old one. When anything is uncertain, the copy stays.
- **Cancelling a start works at every step.** A cancel during the account check, while files are checked, or just before a loader installer or the OptiFine patcher runs now ends the start, with the same result as cancelling its download.
- **An offline start no longer depends on the network.** When a saved proxy password could not be read, even a fully installed version refused to start. The launcher now needs its network connection only when a file has to be downloaded.
- A damaged Java that the launcher installed is passed over, and a managed Java is reused only after its files check out.
- Start options in quotes are read as written: a quoted path that ends in a backslash, an apostrophe inside quotes and single-quoted parts of a path no longer break the start.
- **Downloads wait when a server asks them to.** Pack files, parts of large files, redirects and the download source test now wait as long as the server says, instead of asking again at once and being refused again.
- An interrupted modpack install is checked before it offers a retry, and a retry keeps the parts it already has.
- Replacing a mod that bundles others checks every mod ID it declares, for every loader, and refuses a replacement that drops all of them.
- Installing from Modrinth checks for a duplicate after the file arrives, and a cancel stops its lookups. The CurseForge checks go on when Modrinth is down, and a Modrinth lookup that fails half way keeps the files it already identified.
- CurseForge refuses an install whose incompatible project is enabled in any folder of the instance, and an update check that reaches CurseForge's page limit says it is incomplete.
- Deleting resources and switching a loader finish or roll back at the next start when they were interrupted, for example by closing the launcher. An interrupted resource update or instance restore waits for you to confirm its recovery in the Library before that instance starts. Files that had to stay are named in the log.
- Custom instance icons stay while a local backup uses them, and icons nothing uses any more are removed.
- **Running games stay tracked.** If a game record from the last session cannot be read or checked, the launcher waits until it can before it starts that instance or writes to it, and playtime is saved before the launcher stops watching a game.
- Imported servers show the port they actually start on. A setting missing from or removed in `server.properties` reads as the server's default, such as Easy difficulty. Long console lines keep the mark that they were cut, and when the EULA choice cannot be saved, `eula.txt` is put back.
- The network check no longer calls your public address stable when a tunnel hides a difference or only one server answered.
- A proxy test uses saved credentials only for the address they were saved for.
- **An update installs into the folder the launcher runs from.** A moved installation used to stay old while a second copy was installed elsewhere. Resetting the launcher removes downloaded updates from the other channel, and a failed check for updates no longer changes the channel shown in Settings.
- Lumen does not start an approved step whose turn has expired: a change, a server start or clearing the download history. Its wait for a server's console has a limit, and its lookups share Modrinth's wait with the rest of the launcher.
- A crash report that changed after you reviewed it asks for review again before it is exported.
- **Home shows a crash once, in its card.** The card appears only for the instance in the dock, no longer also as a notification, and you can close it. Starting again clears it. When you cancel an automatic second start, or the launcher calls it off, the crash is reported instead of disappearing.
- Release builds no longer contain folder names from the build machine.
- The Home account picker labels a Microsoft account "Microsoft" in English, Spanish, Japanese, Korean and Russian too, as every other page does, instead of a word for a licensed copy.
- The proxy settings say how saved proxy credentials are kept: encrypted with Windows DPAPI for your Windows user in the launcher's data folder. They used to name the Windows credential store, which the launcher does not use.
- A skin URL for the local preview must start with https://. An http:// address used to be accepted and then stayed blank, because the window loads pictures only over https.
- Minecraft 1.13 (LWJGL 3.1.6) also gets the automatic second start after the LWJGL crash at start.
- The crash diagnosis no longer misses a crash report written in the same second the game started, and no longer picks up one from an earlier start.
- A modpack install that was stopped after its folder was in place is finished and linked to its instance once the launcher finds the folder, also when only the letter case of the folder name changed.
- A new instance never takes a folder name that a stopped restore or update still holds, and a folder that cannot be read no longer makes every name look taken: creating the instance reports the error instead.

## [0.7.0-rc.4] - 2026-12-14

Versions that other launchers installed start now. This build also replaces the remaining hard cuts between contents with short transitions.

### Changed
- **The last eight weeks are solid columns**, one for every seven days with the last seven on the right, on the Library's cards and in an instance's overview. They were rings with small dots, and a single played week looked like a dotted disc. The columns rise once when they appear, and a screen reader hears what each one holds.
- **One section leaves before the next one comes.** In Settings, an instance, Multiplayer, Discover and the create dialog the old content used to be replaced in a single frame. It fades out towards its side now, the new one follows, and panels grow or shrink to their new height.
- **A search in the Library glides.** What drops out fades where it stood, and the remaining groups, cards and icons move to their new places together. The search for a page or a command keeps one highlight that slides from row to row, and no longer replays the whole list for every letter.
- An instance opens beside its card and fades in, where the panel used to rush across the window.
- Switches inside dialogs slide like the ones outside.
- Small signs for what just happened: Home underlines the details that change with another instance, a running game lights the edge of its card, a saved setting and a finished install are ticked off, and the pictured arrow keys in the command search go down with yours.
- In Discover the note about shaders stands below the content types, so picking one never moves the others from under the pointer.

### Fixed

- **Versions installed by other launchers start.** Some launchers keep the game and its loader together in one version file instead of two. This launcher took such files for damaged ones and blocked every one of them. It reads them now, with Fabric, Forge, NeoForge, OptiFine or no loader, finds the Minecraft version inside, and does not rewrite those files.
- Those versions also show their loader build, find the right mods, and export as a pack with the right versions. Pack formats have no entry for OptiFine, so a pack leaves it out.
- Installing the loader build that an instance already has repairs the loader and keeps the instance's own start options. They were lost before.
- Installing a loader stops when another launcher keeps a complete version of its own under the same name. That version was replaced before.
- A modpack update checks which loader is really installed in the instance.
- Repairs and copies keep more of an instance's own version file: a reinstall of the same loader build only refreshes its libraries, and a copy brings its client and start options along.
- Resetting the launcher waits for a virus scanner that holds a saved key for a moment. When the reset cannot finish, every key goes back to its place.
- A download that a virus scanner holds for a moment is kept and goes on, where it used to start again from zero.
- The glass slider in the top bar slides to the page you click. It used to appear there at once.
- Discarding edits while an instance's settings are being saved keeps what the save stored. The old values came back before, and the next save could write them. Settings that are opened again right after a save show what was saved, also when the Library could not be read again, and leaving them while they are saved waits for the save.
- After an instance is hidden or moved to the Recycle Bin, the keyboard focus goes to the next card right away. From a card's menu it was lost, and jumped out of the search field on the next letter.
- Checking for updates from Gitee works on networks that Gitee limits, such as a campus, an office or a VPN shared by many people. The launcher then asks Gitee for its latest release directly, and if that fails too, the message names the limit.

## [0.7.0-rc.3] - 2026-12-13

Old Forge builds install now. The rest of this build is another full review of the code and the interface, with the fixes it led to.

### Added
- **Old Forge builds install**, such as those for Minecraft 1.7.10, 1.8.9 and 1.12.2. Their installers use an older layout, which the launcher refused with a version mismatch. It reads that layout itself now, so no installer has to run.
- Forge versions older than 1.7.10 are marked **Not supported** in the version lists, and so are the 1.7.10 builds before 10.13.1.1217, which cannot start on current Java 8. An install that asks for one stops before the game is downloaded.
- **Force stop for a server left running by an earlier session.** After a crash the launcher could see such a server but not stop it. It asks first, and checks that the process is still the same one.
- **A game folder on a drive that is not connected is marked in the Library.** Home and the Library say what to do, and the instances return when the drive does. Network folders and slow drives are never marked.

### Changed
- **Download progress is a solid bar.** It used to be rows of small dots that read as a dashed line. On the Downloads page loose dots drift ahead of the bar and fly into it; the task list, the download button and Discover show the bar alone.
- **Smoother changes between screens.** Home fades out and in with the pages around it, loading lists close to the height of what they loaded, and the last finished download leaves without a jump.
- The instance page's header and tabs share the colour of the page below them.
- Dialogs and the instance page dim what is behind them more clearly in the light theme.
- Menus are denser, so less of the world shows through their text.
- Update and history rows in an instance show name, source and action in their own columns.
- Clearing the filters in Discover clears matching, version and loader together.
- Small groups in the Library stand side by side when there is room, so fewer rows stay half empty.
- An empty Lumen conversation starts under Lumen's star, and an empty download queue shows a landing tray.
- In the Lite effects tier the character on Home stands on a small island.
- On the accounts page the skin stage starts higher in wide windows, and its floor is lit.
- The latency lines on the Multiplayer page are thicker, and fast and slow servers have their own colours.

### Fixed

**Your data**
- Converting, restoring or exporting an instance that is cut off halfway no longer leaves a half-finished one that looks complete. What was unfinished is named, and backups and exports wait for it.
- Deleting several files checks every folder first, puts everything back when one fails, and says what was done. Deleting from a row's menu names that one file and leaves the ticked ones alone.
- An export names the loader that is installed now and stops when the game version cannot be told.
- Deleting a version stops when another version may still need it.
- Each server keeps its own settings while you type, **Start** saves what is on screen first, and the launcher asks before it drops edits.
- Updating the launcher asks about unsaved work before it closes.
- Setup never closes a running launcher unless a person at the screen agrees.
- **An update is only offered when it was published later** than what you have, and it only replaces the file that was checked. Switching content off or on never overwrites a file that appeared in the meantime.
- One damaged update record no longer hides the others. A CurseForge update is only taken over when the new file is complete.
- Importing several files adds all of them or none, and a world import that is cut off leaves nothing in the saves folder.
- Imported instances keep their own worlds and settings from the first moment. A source file that is in use stops the import with its path.
- A shared pack that its importers would refuse as too large is stopped before it is written, and cancelling works to the end.
- A backup that contains another pack's manifest restores as your backup.
- Play time survives a restart of the launcher and a failed save, and is counted once.

**Accounts and privacy**
- An automatic renewal keeps the new expiry, name and skin, so the sign-in does not end early.
- Failed sign-ins say why: no Minecraft licence, an expired grant, an Xbox restriction, too many requests or a proxy that does not answer.
- Logs and shared files hide quoted secrets, all kinds of proxy addresses and the passwords of login commands.

**Launching and installing**
- A game that ends right after it starts keeps its crash notice. The whole message and its actions are visible.
- A Forge or NeoForge installer that ends early, for example because it cannot reach its download servers, reports that files are missing instead of leaving an instance that cannot start.
- **One installation has one progress** over all its files. It used to start again for every dependency. The speed and the remaining time count only what is really downloaded.
- A slow download is no longer ended after ten minutes while it still makes progress.
- A modpack's loader version that a download mirror does not list yet is looked up at its publisher.
- A modpack installs under its own name when the name is left empty. Suggested instance names are always valid and free.
- A client file that you modified is kept, and the game starts from a verified copy.
- The game never starts with a 32-bit Java, and a version profile no longer overrides the memory you chose.
- When no installed Java fits, or the chosen one does not, the launcher names the version that is needed and the setting to change. It used to report an unexpected error.
- Loader profiles on old versions keep their game and Java arguments, and incomplete sound and language files of old versions are repaired.
- Installing OptiFine again updates its file records and keeps your changes to the profile.
- A server whose installation failed stays in the list with **Install and start** for another try, and a status check ends after ten seconds.
- Versions are sorted by number, also under a loader's profile.

**Finding and changing things**
- Discover shows progress on a project while it installs. The space for it stayed empty.
- A project without a fitting release offers another instance instead of an installation that cannot work.
- Search in Settings finds every control. A wrong value stays marked until it is corrected, and resetting a page only changes what that page shows.
- The full page of an instance opens on the tab that the drawer showed.
- Checking for updates shows that it is checking.
- An instance picked while another installation runs stays selected.
- A server that answers with something else than a game server status is told apart from one that does not answer.
- Screenshots that cannot be shown say why.
- Instances with OptiFine alone can browse mods for their game version.
- An update whose dependency must be downloaded by hand names the file, the link and the folder.
- Checking for updates also covers resource packs and shaders on an instance without a mod loader.
- The preview of a modpack update follows the choices you make for changed files.
- A notification no longer covers the buttons of a dialog.
- The page titles of Discover, Multiplayer and Settings are as sharp as the others.

**Lumen**
- A long answer that the model cuts off is shown with a note, and an empty one offers **Retry**.
- Refusing an action while the AI service cannot be reached unlocks the input again.
- A tool call with arguments that the tool does not know is refused before it is put to you or run.

**Keyboard, focus and screen readers**
- The focus stays where it was after switching content off or on, pausing a download, saving settings or adding a project.
- Every ended download is announced, also when several end at once.
- The focus ring on buttons at the edge of the top bar's menus and in light dialogs is no longer cut off or too faint.
- Fields on an instance's page scroll clear of the save bar and the tabs.
- The hint for Lumen names its real shortcut, **Ctrl+Shift+K**.

## [0.7.0-rc.2] - 2026-12-12

A full review of the code and the interface went into this build. It only fixes and polishes.

### Changed
- **Deeper glass in the light theme.** Light glass has real shading, a darker edge and a contact shadow, so it stands out on a light world.
- **Content panels are frosted glass.** Library, Discover, Multiplayer and Settings panels blur the world behind them into smooth light. Lite, reduced transparency and high contrast keep solid panels.
- **The first-run setup looks like the rest of the launcher.** It uses the same frosted glass, controls and buttons as Settings, and its card keeps one size from step to step.
- **Held controls sway smoothly** instead of twitching, and bend less the smaller they are.
- The Home pose is chosen from a small switch that no longer covers the character.
- Arrows on lists and menus point where their panel opens. Scrollbars no longer show the system's arrow buttons.
- **Hide works for every instance.** Anything you hide can be shown again from **Hidden**; removing an instance stays a separate, confirmed action on its page.
- **Closing the launcher while one of its servers runs** asks first, then saves the world and stops the server.

### Fixed

**Your data**
- A backup restore or modpack update that was cut off no longer makes an instance disappear. The Library names it and recovers it.
- A game folder on a drive that is offline keeps its instances and their settings, and a launch or download says that the drive is missing.
- A copy that an antivirus program makes and removes while the launcher lists a folder no longer stops a mod update or a backup.
- A backup that cannot finish because the game is still writing its files says so.
- A failed loader change keeps its backup and puts the old version back. Copying, converting and updating no longer remove files of yours that look like the launcher's own.
- Removing a game folder, hiding or recycling several instances, and turning several mods on or off report exactly what was done when one of them fails.
- Unsaved instance, server and settings edits survive a refresh, and the launcher asks before it drops them.
- Importing mods, worlds or datapacks leaves no half-written file behind, and mixed drops sort each file into its place.

**Accounts and privacy**
- **Your Lumen key only goes to the address you entered it for.** A key saved by an earlier version waits for your confirmation. Changing the service starts a new conversation.
- Cancelling a sign-in, removing an account or resetting the launcher also stops a sign-in that is still on its way.
- A failed reset gives back the saved keys, and a failed settings save keeps the proxy password in use.
- Game logs hide more kinds of tokens when you copy them.

**Downloads and launching**
- Cancelling works at once while the launcher looks up files, waits for a speed limit or installs a loader. A failed installation puts the previous files back.
- The launcher waits as long as a busy server asks, and tries another source meanwhile.
- A retried download only goes into the game folder it was meant for, and the launcher names that folder when another one is open. A retried modpack shows up in the Library when it is done.
- Downloads and its panel in the top bar say why a task failed, and the end of a download is announced on every page.
- Crash reports, logs and playtime belong to the game that ran, not to the instance that is selected. A game that is still running after a restart is recognised.
- Java is checked in full before it replaces an installed one, and a version that builds on another uses the newest Java either of them needs.

**Updates and installation**
- The Stable channel says when no stable version exists yet instead of reporting an error.
- Switching the channel or the source discards an update that was downloaded for the old one. Cancel also works while the launcher prepares the download.
- The installer never closes a running launcher without asking, and a failed update leaves the old launcher in place.
- A quoted line in the release notes can no longer freeze the launcher.

**Servers and multiplayer**
- A server start that you cancel stays cancelled, and **Force stop** works while a normal stop is waiting.
- A server left over from an earlier session is shown with its process number instead of as stopped.
- Editing a saved server can no longer overwrite another one, and IPv6 addresses such as `[::1]` can be joined.
- The network check finishes on time and counts the servers it really asked.

**Interface and accessibility**
- The command palette shows its matches again while you type.
- Your face stays in the top bar with reduced motion and in high contrast.
- The library list shows loader names in full and says what is wrong with an instance. Cut-off texts in the create dialog, Accounts and Settings are complete.
- The number on Library counts only what was added to it, not every finished task.
- The downloads panel, two-line selects, side columns and launch checks line up and leave room for their text.
- The launch check no longer asks for a Java path when an installed Java is used.
- A notification no longer covers the instances on Home, and stays while you point at it or use it.
- When a search fails, Discover keeps its filters on screen.
- No dots behind text on computers without WebGL2 or in the launch button.
- The keyboard reaches every control, stays inside open dialogs and the first-run setup, and follows what is on screen. Typing with an input method no longer sends unfinished text.
- A field that is not valid yet no longer blocks or joins the saving of other settings.

## [0.7.0-rc.1] - 2026-12-11

The first release candidate. Features are frozen from here; the next builds fix and polish.

### Changed
- **Liquid glass you can see.** Glass controls, menus and bars visibly bend the world behind them at their rims. Edges have a brighter highlight on the lit side over a darker outer line.
- **Press light.** Pressing a glass control lights it from under the pointer, and the light spreads while you hold.
- **The top bar's slider is a lens.** Hold or drag it and it lifts, magnifying the icon and label beneath it; let go and it settles back into the bar.
- **Glass on glass.** The picker, folder, account and launch controls in the Home dock bend the dock's own frost instead of showing a flat fill, the way the slider bends the top bar.
- **Dialogs are glass.** Dialogs and the command palette are frosted glass sheets; the backdrop behind them dims the world without blurring it.
- The Home animation selector appears as glass when you point at the stage.
- **Card light.** Pointing at a card in Explore or the Library lights the edge of its frame nearest the pointer, over a faint tint; the dot field that sat behind the text is gone.
- One set of design values: colours, sizes, shadows and timings now come from a shared set of design tokens, so matching parts look the same everywhere.

### Fixed
- While you drag the navigation slider, the item it left no longer shows a grey pressed fill.
- The command palette's section headings no longer cut a solid band across it; rows fade as they scroll under them.
- The command palette and the instance comparison no longer draw stray vertical lines along their top edge.
- Holding the launch button keeps its label readable in the light theme.
- With reduced motion, pressing a glass control only lights it; it no longer bends.
- On computers without WebGL2, dialogs, toasts and the instance drawer turn solid along with the other glass, and the top bar's lens stays off.
- A keyboard focus ring in the top bar is no longer clipped while the slider is held.
- The Home animation selector leaves no outline behind while it is hidden during a launch.
- Holding a glass control still no longer keeps the computer redrawing it every frame.
- In Explore, moving the pointer across results no longer leaves the pointer light behind on the rows it passed.

## [0.7.0-beta.6] - 2026-12-11

### Added
- **Turn your character.** Drag the Home character sideways to see it from every side; it eases back when you let go.
- **Icon names.** Buttons that show only an icon show their name in a small tip on hover or keyboard focus.
- **Lists arrive row by row**: Library cards, worlds, content, the version list, downloads and saved servers. Discover results rise into place as they scroll into view.
- **Clear the whole download history** from Downloads.
- The play rings in an instance's overview are captioned "Last 8 weeks" and show that span's playtime.

### Changed
- **New opening.** The VOXELIGHT wordmark rises out of the terrain and falls back to wake the world.
- **Page changes have depth**: the old page recedes as the new one lands.
- **Loading turns into content without a cut.** Discover, Downloads, Worlds and Content skeletons dissolve into their rows, and switching game folders crossfades through the skeleton. Discover's icons sharpen in instead of popping.
- **The instance drawer grows into the full page**, with its icon and name moving to the page header.
- **Launch progress** is a lit dot field with a soft frontier, a passing light, an edge glow and an ignition; the preparing spinner turns.
- **Downloads percent** uses the interface typeface, and changed digits roll into place. The dot-matrix digits are gone.
- **Background images.** The 3D world stays in front of a chosen image; turn off **World over the image** in Settings → Appearance to show the image alone. The top bar stays glass over the photo, and in the dark theme it takes on the photo's colour. It deepens only where the photo would make its labels hard to read.
- **Controls.** Selected items use a solid ring with corner marks; the slider is glass; check marks are smooth; dotted rules are solid.
- **Create instance** has one wide column of choices with the settings beside it.
- **One "Import existing games" entry** replaces two. Game folders are added in place, and other launchers' instances are copied; the dialog says which.
- The fluted header of the command palette and the instance comparison reads as soft glass instead of hard stripes.
- Clearer icons, labels and empty states across the app. For example, Discover on a vanilla instance says it has no mod loader, and card dates leave out the current year.

### Fixed
- **CurseForge showed as unavailable in official builds** unless you had saved your own key. The built-in key now counts.
- Another instance can be launched while a game is running.
- A modpack instance shows its real game version instead of its folder name.
- The full instance page no longer flashes the version icon when it opens from the drawer.
- Headings in release notes inside the app show as headings instead of `####` text.
- The Downloads popover opens at its final size.
- No dotted line under the top bar after choosing a background image.
- A resting pointer's orbit fades out instead of looking like a loading spinner; trailing pointer dots are no longer cut off.
- The navigation lens slides again while it is dragged, and the session mark no longer overlaps the account ring.

## [0.7.0-beta.5] - 2026-12-10

### Notes
- **The layout is new.** Every page was rebuilt around a top bar with five destinations (Home, Library, Discover, Multiplayer, Settings) and two layers (Downloads and Players). Nothing in your instances, accounts or game folders changes.

### Added
- **Top bar.** Home, Library, Discover, Multiplayer and Settings sit in one bar with Ctrl+1 to Ctrl+5. Downloads (Ctrl+6, Ctrl+J for the task list) and Players (Ctrl+7) open from their own chips: a task list with progress, problems and finished downloads, and an account list to switch accounts or add one. A search button opens the command palette, and an instance anchor switches the current instance from any page.
- **Instance switcher.** One switcher for the bar and Home, with search, recent instances and the current folder's instances grouped the PCL way.
- **Home hotbar.** The current instance and your four most recent ones sit in a hotbar at the bottom (keys 1 to 5), with a slot to create one.
- **Game folders the PCL way.** The Library shows one game folder at a time with a folder rail to switch, add, rename and reorder folders (files are never touched).
- **Version categories** in Create instance: Release, Snapshot, April Fools and Old, sorted by date either way.
- **Settings save themselves.** Every change is saved as you make it, with a quiet "Saved"; leaving Settings never asks about unsaved changes unless a save failed.
- **Page stations.** Each page has its own camera in the world; changing pages moves the camera, and the dots under the page header fade so titles read clearly. The world pauses under dialogs.
- **Loading rows** are shaped like the content they stand for and lit by a passing band of light.

### Changed
- **Opening.** The VOXELIGHT wordmark is swept by a band of light, holds, and falls into the world in one continuous shot; Launch is ready when the opening ends.
- **Launch, exit, stop and cancel move the world, the sky and the launch button together** instead of the button changing first and the world catching up.
- **The launch button is tinted glass** and keeps its whole width for progress, stage and Cancel; small numbers use tabular digits, and the dot-matrix digits stay on the large Downloads readout.
- **Instance drawer.** One horizontal tab band that stays at the top, one primary action, Content with a single toolbar row, Overview in two wells, and instance settings with a save bar only while something changed.
- **Effects removed in beta.4 are back, reworked:** the card pointer glow, the fluted glass ribbon, the download rate scope and flipping digits, the download completion flight, the navigation trail, the window-rim sweep, the 2.5D skin pedestal, the latency radar and the launch ignition. All of them follow the motion setting (Lite fades only; reduced motion and high contrast show none).
- **One shape per role:** everything you press is a pill, bars, inputs and cards use one corner radius, panels, menus and dialogs another; disabled text uses one colour instead of fading.
- **Toasts appear at the bottom right** so they never cover page-header buttons.
- Every page's header and content start at the same place.
- Version labels read as the game version and loader (`Release 1.21.1 Fabric 0.16.9`); the folder id is in the tooltip.
- Translations in Spanish, Japanese, Korean, Russian and Traditional Chinese were reviewed, and controls that shared a name for screen readers now have distinct names.

### Fixed
- Opening an instance, changing pages and switching the theme stall less: the pause before the first frame after these actions is a third to 40 percent shorter, the theme wave plays from its first frame, and clicking outside closes the command palette as quickly as Esc.
- The Lite opening keeps its wordmark, and the launch button is ready within the opening on slow machines.
- The create dialog fits 800 x 640 and Russian at 1050 px; choosing a loader no longer pushes its version field out of view.
- The Discover filters, the skin workshop presets and the server consent line stay in view at 1050 px.
- Many smaller fixes for contrast, alignment, long Russian texts, the 1050 px window, high contrast and forced colours.

## [0.7.0-beta.4] - 2026-12-04

### Notes
- **Gitee users: install this version manually once.** The Gitee repository moved to `gitee.com/L1angyun/Voxelight_Launcher`. 0.7.0-beta.3 only accepts updates from the old address, so its in-app update over Gitee refuses this release. Download the installer from the Gitee release page once; later updates work in the app again. Updates over GitHub are not affected.

### Added
- **Bring instances over from other launchers.** Voxelight finds game folders and instances of the official launcher, PCL, HMCL, TLauncher, BakaXL, Prism Launcher, MultiMC, the Modrinth App and the CurseForge app. A `.minecraft` folder is used in place as another game folder. An instance of Prism, MultiMC, Modrinth or CurseForge is copied into a new instance with the right version and loader, and its source is never changed. The picker is in the Library's Import menu, its empty state, the empty Home and Settings → Game.
- **Command palette (Ctrl+P)** for pages, instances, shortcuts and Lumen.
- **Compare instances**: pick two or three in the Library and see their version, loader, memory and other settings side by side, with differences marked.
- **Instance overview** shows a launch readiness strip (files, account, Java, memory) and a compact spec plate.
- **Game log minimap**: the log tab shows where errors and warnings are and jumps there on click or drag.
- **Batch actions** in an instance's content show the total size of the selected files.
- **Version series ruler** in Create instance jumps straight to a release series.
- **Skin workshop lighting**: three stage lighting presets for the 3D preview.
- **Scenic view**: hide the interface and watch the world (from the command palette; Esc or any click returns).
- **Quiet state**: when the window loses focus or a game runs, the world pauses and the ambient light dims, which saves power.
- Discover cards say how many of your instances a project fits.
- Empty pages show small voxel drawings with a clear next step.

### Changed
- **The opening and Home are reworked.** The VOXELIGHT wordmark forms from the dot lattice and leaves in place, then the world, the character and the launch console come in one after another. Launch is ready about 1.4 s after the window appears. The launch console is one control from idle to running: it shows progress, the stage and cancel in place and never moves, and it changes between states with a short dissolve.
- **The light theme world reads again.** Near ground is drawn as crisp dots, terrace edges as dotted contours and the distant ridges as a soft stippled tone, so the horizon stands out from the sky. The solid world is a paper model lit from above, with darker sides and creased block edges.
- **Error pages are calm panels**: what went wrong, Retry, and the technical message folded away with a Copy button. Failed searches in Discover show the reason with Retry in place.
- **Modpacks install as new instances.** The Discover modpack tab no longer filters by your selected instance's game version or shows fit hints, and the install dialog lets you choose the game folder when you have more than one. Create instance and Import modpack offer the same choice.
- The theme change wave plays only when light and dark actually change, eases smoothly, and no longer shows an open menu over its first frame. Changing the accent colour cross-fades instead.
- Toasts appear at the top right, below the window bar, instead of covering the recent instances.
- Dialogs without a text field start with focus on their heading instead of a ringed close button.
- Recent instances and the instance picker show the game version (`1.21.1 Fabric`) instead of the raw folder name.

### Removed
- Decorative effects that added noise rather than information: corner brackets and the pointer glow on cards, the fluted ribbon in the palette and compare sheet, the download rate oscilloscope and flipping digits, the download completion flight, the navigation trail, the window-rim completion sweep, the page-header and card scroll fades, the bottom scroll fade, the 2.5D skin pedestal, the latency radar (latency now shows on each server row) and the ignition wipe on the launch button.

### Fixed
- Keyboard focus stays on the launch console through launch, starting and running, and the launch button shows a focus ring in Lite, reduced motion, high contrast and forced colours.
- The Lite home shows the character again instead of only its shadow.
- The modpack dialog's "Include optional files" option no longer shows as an empty framed bar with a scrollbar; checkboxes in forms keep their size.
- The status line no longer flashes "0 files checked" while preparing, and the elapsed time no longer jumps back to 0:00 when the game stops. A crash exit is reported as an error.
- Dialog backdrops no longer lose their blur on close, range sliders are no longer bright white in dark mode, and disabled fields look disabled.
- A running instance no longer offers Launch in the Library, and shows one status mark.
- The Discover project drawer no longer jumps when loading ends and does not offer Install while it loads.
- Confirmations for removing a server, an account or the download history name what they do.
- The wardrobe no longer says there are no capes while the profile loads, and the auto-rotate toggle shows when it is on.
- Lumen's approval cards stay fully visible, describe tools in your language and show no raw JSON.
- The command palette stays anchored while you type, scrolls with the keyboard but not under the mouse, and Ctrl+P no longer opens the print preview.
- Folder import: a folder that belongs to another launcher's instance is not offered for use in place, a discovered folder needs your confirmation before Voxelight writes to it, and a standalone game folder is no longer refused because of an unrelated file above it.
- Choosing an instance in the palette while Settings has unsaved changes waits for your answer and keeps a valid selection.
- Many smaller layout fixes for long Russian texts, the 1050 px window and high contrast.

## [0.7.0-beta.3] - 2026-11-28

### Added
- **Voxelight Setup**: a new installer in the launcher's own design language. It follows the Windows light/dark theme and accent colour, shows the install folder, options and progress on the dotted lattice, refuses downgrades and asks you to close a running launcher first. The self-updater and silent installs pass straight through to the NSIS installer inside it. Without WebView2 it falls back to the classic installer, which installs WebView2.
- **CurseForge required dependencies** are installed together with the file you pick, in one transaction with rollback. Dependencies of another category (a resource pack that needs a mod) are checked, not installed.
- **Discover paging and sorting**: Load more, sort options for each source, a result count, and version paging in the project drawer.
- **Restricted CurseForge files** get a manual-download section that names the exact file, links to its page and tells you which folder it goes in.
- **Colour presets** from traditional Chinese colours (靛青, 孔雀蓝, 碧青, 竹绿, 芦苇绿, 朱红, 海棠红, 玫瑰红, 青莲, 琥珀黄, 燕羽灰) next to "Follow system" and a custom colour.
- **First run** introduces Lumen, the optional assistant, and the appearance preview has a "Replay entrance animation" button.
- **Settings** warns before leaving with unsaved changes (including typed keys and proxy credentials), and Library, Downloads and Settings keep their view state while the app runs.
- **Ambient light**: soft fields of colour now breathe behind every page, tinted by your accent or colour preset, so the liquid glass has something to show. You can pick your own background image for the whole app; Lite and reduced motion keep the colours still.

### Changed
- **Instances work like PCL and HMCL.** Every instance is a version folder (`versions/<name>/`) in a game folder, so versions installed by other launchers appear as instances without an import step. You can add several game folders and switch between them, give any instance its own game directory (optionally copying its worlds), copy an instance, and delete one to the Recycle Bin after confirming. Creating, importing and copying make new version folders; Voxelight instances from earlier versions keep working and can be converted.
- The accent follows the Windows system accent by default. Voxelight no longer has a brand colour of its own; when the system colour cannot be read, Windows' default blue is used.
- Instance icons are isometric voxel cubes coloured by loader, and loader versions installed by other launchers (such as `1.21.1-fabric-0.19.3`) are recognised.
- Texts no longer use "·" as a separator; names and descriptions read naturally in every language.
- Changing the scene or material in the first-run and appearance previews now transitions smoothly instead of rebuilding the scene.
- Buttons, toggles, menus and dialogs move on spring curves, and spacing, type sizes, icon sizes and notifications follow one shared scale.
- Buttons, selection lists, drop-down menus and empty states got a consistent look: one icon size per button size, frosted menus and framed empty states.
- Every page got a visual pass in the same language: Home and the window frame, the first-run tour (anchored at the top, with a focused heading), the keyboard shortcut list (grouped, with merged alternatives), Discover cards and the install-target dialog, Multiplayer and Downloads, Accounts, Settings, Lumen, the Library grid, the Create instance dialog (an always-visible version list) and the instance detail tabs.

### Fixed
- **Versions installed by other launchers start again.** Their version JSON is left untouched and the game launches from metadata verified against Mojang's manifest, instead of failing with "无法确认现有版本配置的来源". A local file that adds `inheritsFrom` to a vanilla id can no longer slip extra arguments past this check.
- **Confirmations wait for your answer.** In the desktop app the browser's confirm box did not block, so removing content, restoring a backup, changing a loader, applying a modpack update, clearing downloads or removing a server could go ahead without a real answer. These now ask in a launcher dialog, Cancel has the initial focus, and destructive choices are marked red.
- A loader switch can no longer overwrite a version that other instances share (such as the vanilla `1.21.1` folder), and a profile at an official version id is always checked against Mojang's manifest.
- Lumen and MCP can create instances again, re-importing a personal backup works when the original name is free, and a failed "create instance" task is no longer retried as a plain vanilla install.
- Discover and Multiplayer use exactly the instance you selected, including right after start-up.
- The home character's head now follows the pointer in the right direction and eases back when the pointer leaves.
- The voxel hover highlight no longer stays on pages other than Home.
- Library version icons no longer show an offset dotted backdrop and a stray corner mark.
- Character previews no longer fill the download history, and old preview entries are removed once.
- The installer no longer suggests a deleted temporary folder as the install location, and its pages use the system UI font instead of SimSun.
- The launch button's label stays readable in every state: the pointer halo outlines the button instead of circling over its text, and fades over a button that is briefly unavailable.

## [0.7.0-beta.2] - 2026-11-27

_Pre-release beta for 0.7.0._

### Security
- **Lumen**:
  - Crash wake-ups run read-only.
  - Installing mods or packs, changing loaders, starting or saving servers, joining a server and retrying failed downloads always ask first, even in Full access.
  - At most three changes run without approval per message.
  - Tool output is passed to the model as untrusted data.
  - Approval cards name the real instance, project and server, run exactly what was shown, and can be decided per action.
  - Focus no longer lands on the approve button.
  - A stop you confirm is no longer treated as a crash.
- **MCP**:
  - A slow write is no longer abandoned at the 120 s deadline, which could leave the download queue stuck until restart.
  - Stopping or restarting the server, or rotating its token, cancels queued writes, and every write rechecks the permission after it gets its turn.
  - New error texts explain a busy or reserved port.
- **Log redaction**: masks Minecraft session tokens (including the 1.7/1.8 `Session ID is token:…` line, `--accessToken` arguments and JWTs), provider API keys and the masked key fragments providers echo back, before logs or errors reach the UI, Lumen or diagnostic exports.
- **Imported Forge/NeoForge servers**: `win_args.txt` is checked against an allowlist of printable-ASCII options. `-XX:VMOptionsFile`, `-XX:Flags` and similar indirections are refused, and application paths must stay inside the server folder.
- **Online OptiFine installation is turned off**, because there is no trustworthy hash for the mirrored installer. Import the official installer JAR from optifine.net instead.

### Changed
- **Loader switches**:
  - Back up the instance before anything is installed.
  - Explain why a backup is impossible (links, size, file count, free space), and offer to switch without a backup only after a second confirmation.
  - Keep only the newest two automatic switch backups.
- **Factory reset**:
  - Erases saved keys before it commits and finishes account sign-out removal at the next start, so a crash can no longer leave keys behind.
  - Its texts now say what happened when it could not finish.

### Fixed
- **Downloads and imports**:
  - Clearing unfinished downloads keeps only the partial files a paused or retryable task can still resume.
  - Listing a world's data packs no longer renames files.
  - Disabling a folder data pack really unloads it.
  - A new file drop no longer breaks an import from an earlier drop.
  - Import size limits follow the detected pack format.
- **Network check**: recognises the tunnel that a local proxy opens in TUN mode instead of reporting the proxy's address as a direct-connect address, and a local web server is no longer offered as a proxy.
- **Beta channel**: no longer falls back to the stable feed when GitHub rate-limits.
- **Interface**:
  - The empty home page keeps its two actions on one row.
  - The sound checkbox in Appearance settings sits beside its label.
  - Discover names vanilla targets in the interface language.
  - The first-run card no longer half-covers the home page.
  - Clicking the Lumen permission caption no longer switches it to Read-only.
  - The file-drop overlay has its shadow again.
- **Translations**: corrected for Traditional Chinese, Japanese, Korean, Russian and Spanish.

## [0.7.0-beta.1] - 2026-11-26

_Pre-release beta for 0.7.0._

### Added
- **Lumen & local MCP server**: Optional built-in BYO-API assistant (`OpenAI-compatible` & `Anthropic` providers, plus local loopback servers such as Ollama/LM Studio) with 39 curated launcher tools across Read-only, Controlled (explicit per-action confirmation), and Full access tiers, Windows DPAPI key storage, and an opt-in `127.0.0.1` Streamable HTTP JSON-RPC 2.0 MCP server with per-session Bearer token rotation and Host/Origin checks. Completely invisible outside **Settings → Lumen & MCP** until configured.
- **Proactive Lumen wake-ups**: Automatic crash wake-up on abnormal game exit (configurable toggle) plus contextual help shortcuts on instance log errors, failed downloads, and restricted NAT checks (active only when Lumen is configured).
- **Voxelight-styled 4-step OOBE**: Interactive first-run welcome setup with live 3D world scene/material/theme/language preview, quick offline player creation, runtime/Java/memory/proxy check, and workspace orientation.
- **Factory reset**: **Settings → General → Restore initial state** clears settings, accounts, DPAPI tokens/keys, instance registrations, download history, and stops MCP while never deleting Minecraft game directories, worlds, mods, backups, or server files.
- **Local & Windows system proxy auto-detection**: Detects Windows system proxy (WinHTTP), PAC URLs, environment variables, and common local HTTP proxy listeners (`127.0.0.1`) with one-click adoption in Settings and OOBE.
- **7 interface languages**: Added Traditional Chinese (`zh-TW`), Japanese (`ja-JP`), Korean (`ko-KR`), Russian (`ru-RU`), and Spanish (`es-ES`) alongside Simplified Chinese (`zh-CN`) and English (`en-US`), with full system-locale mapping, native Windows CJK font stacks, and diagnostic report localization.
- **Version management & Beta update channel**: Added `scripts/version.mjs` (`npm run version:check` / `npm run version:set`), pre-release packaging support (`--prerelease`) in release metadata and asset staging scripts, and an opt-in **Update channel** selector (**Stable** / **Beta**) in **Settings → About** with full SemVer 2.0.0 ordering, GitHub/Gitee pre-release discovery, and independent stable/beta anti-downgrade watermarks.
- **Loader switching, OptiFine, MultiMC / MCBBS import, drag-and-drop, and STUN network check**: Change the loader of existing instances, install OptiFine via local installer JAR or BMCLAPI, import MultiMC / Prism / MCBBS modpacks, drag-and-drop mods/modpacks/skins, import JAR / folder / `win_args.txt` third-party servers, and diagnose IPv4/IPv6 NAT reachability.

### Changed
- Unified all system-capable launcher defaults (`theme`, `language`, `accentSource`, `proxyMode`, `gameProxyMode`) to `"system"`, with native initial window background matching Windows light/dark mode to prevent white/black startup flashes.
- Streamlined `README.md` and `README.zh-CN.md` into concise release-ready documentation.

### Fixed
- Hardened local MCP concurrency and shutdown to eliminate factory-reset / operation-lock deadlocks and single-threaded request stalls.
- Prevented untrusted config preset imports from overriding Lumen provider/base URL endpoints or silently enabling proactive crash wake-ups.
- Removed download pause checkpoints from read-only local resource directory scans so browsing mods never blocks while a download is paused.
- Hardened Lumen status error handling (fail-closed zero-presence), session persistence across dialog close/reopen, response size bounds, live permission re-checks, and bare Bearer token log redaction.

## [0.6.0] - 2026-11-23

### Added
- In-app self-updater checking GitHub and Gitee concurrently with SHA-256 verification and downgrade protection.
- Online modpack updates with diff plans, user-edit preservation, and automatic backup/restore recovery.
- Custom Windows NSIS installer with Voxelight branding, bilingual pages, current-user install mode, and opt-in app-data deletion on uninstall.
- Live instance game log viewer, batch resource controls, and automatic download source selection (Official vs BMCLAPI).

## [0.5.0] - 2026-11-12

### Added
- Initial public preview of Voxelight Launcher featuring the 3D WebGL world scene (`Horizon` / `Massif`, `Lattice` / `Solid`), instance management, Modrinth & CurseForge discovery, Microsoft/offline/Authlib accounts with 3D skin viewer, unified downloads, and local vanilla server management.
