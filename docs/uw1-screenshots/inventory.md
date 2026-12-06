# UW1 wording inventory

Every user-visible string in the iPhone, Mac and Watch apps and the JesseKit sources they show, as it read on `main` at 3d27ade (`file:line` is on that commit), with the text after this pass. Generated from the source, not typed by hand: each row is a whole string literal, with any literal nested inside an interpolation kept as written (`\(bridgeVersion ?? "unknown")`), and with no shortening.

The third column is the new text, or `kept` with a one-word reason:

- `passes`: meets all six tests as written.
- `field`: a connection field label or hint he types into (exception a), including one-word labels such as `port`.
- `exempt`: names the bridge where he has to update or check the bridge itself (exception b), or is a label the task kept (Bridge ops, Away mode, Vault diagnostics).
- `shared`: checked against a fixture shared with the bridge, or sent inside a message.
- `accessibility`: a VoiceOver label, left alone with its identifier.
- `diagnostic`: shown only on a diagnostics screen he opens on purpose (the offline lookup gate's verdicts, on Vault diagnostics).
- `not shown`: an input the app matches or sends, never drawn on a screen (the location and health relevance keyword lists, the on-device classifier's guide, a web view's viewport setting).

A row whose new text is `(removed)` no longer appears; the three location status rows now appear only when their value is not the normal one.

Out of scope and not listed: JesseOps (Ops, Schedule, Away mode), Vault diagnostics, Studio runs, Work, and strings the bridge sends. A few rows are log or developer text that the scan could not tell from screen text; they are marked `kept`.

One row is edited by hand: the Owner name placeholder used to be a real person's name, which is withheld here.

| file:line | current text | new text |
|---|---|---|
| Jesse/Jesse/TurnArtifactsView.swift:94 | No longer available on the bridge | No longer available |
| Jesse/Jesse/TurnArtifactsView.swift:98 | Try again | kept: passes |
| Jesse/Jesse/TurnArtifactsView.swift:196 | \(artifact.filename), \(artifact.displaySize) | kept: accessibility |
| Jesse/Jesse/TurnArtifactsView.swift:362 | width=device-width, initial-scale=1, minimum-scale=1, maximum-scale=8 | kept: not shown |
| Jesse/Jesse/TurnArtifactsView.swift:363 | width=device-width, initial-scale=1, user-scalable=no | kept: not shown |
| Jesse/Jesse/TurnArtifactsView.swift:367 | Content-Security-Policy / default-src 'none'; style-src 'unsafe-inline' | kept: passes |
| Jesse/Jesse/TurnArtifactsView.swift:547 | Done | kept: passes |
| Jesse/Jesse/TurnArtifactsView.swift:559 | Save to Photos | kept: accessibility |
| Jesse/Jesse/TurnArtifactsView.swift:617 | Photos access is off | kept: passes |
| Jesse/Jesse/TurnArtifactsView.swift:618 | Allow adding photos for Jesse in Settings to save this picture. | kept: passes |
| Jesse/Jesse/TurnArtifactsView.swift:628 | Saved / Added to your photo library. | kept: passes |
| Jesse/Jesse/TurnArtifactsView.swift:632 | Couldn't save | kept: passes |
| Jesse/Jesse/QRScannerView.swift:71 | Camera access was denied. Enable it in Settings to scan the pairing QR. | kept: passes |
| Jesse/Jesse/QRScannerView.swift:76 | Camera access is unavailable. Enable it in Settings to scan the pairing QR, or enter the host and token by hand. | kept: passes |
| Jesse/Jesse/QRScannerView.swift:84 | No usable camera was found on this device. | kept: passes |
| Jesse/Jesse/QRScannerView.swift:91 | Couldn't start the camera for scanning. | kept: passes |
| Jesse/Jesse/PromptStore.swift:84 | the user | kept: passes |
| Jesse/Jesse/Log.swift:43 | \(message, privacy: .public) | kept: passes |
| Jesse/Jesse/JesseClient.swift:744 | \(short) (\(build)) | kept: passes |
| Jesse/Jesse/JesseClient.swift:875 | Held until the phone is unlocked: Apple Health can't be read while it is locked. | kept: passes |
| Jesse/Jesse/LocationRelevanceClassifier.swift:51 | near me / near here / around here / round here / near by | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:56 | how far is / how far to / how far from / how far away / how far's | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:57 | how long to get to / how long does it take to get to | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:58 | walking distance / driving distance / walk to / drive to / cycle to | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:59 | get to / open now / open right now / still open | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:60 | where am i / where i am / this area / around the corner | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:61 | closest to me / nearest to me / on my way / from here / to here | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:63 | vicino a me / qui vicino / qua vicino / piu vicino / più vicino | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:64 | quanto dista / quanto e lontano / quanto è lontano / quanto ci vuole | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:65 | a piedi / in macchina / aperto adesso / aperto ora / e aperto | kept: not shown |
| Jesse/Jesse/LocationRelevanceClassifier.swift:66 | è aperto / dove sono / dove mi trovo / da qui / in zona / qui intorno | kept: not shown |
| Jesse/Jesse/PhoneWatchConnectivity.swift:50 | Couldn't understand the audio. | kept: passes |
| Jesse/Jesse/PhoneWatchConnectivity.swift:55 | No audio was received. | kept: passes |
| Jesse/Jesse/SelectableDocumentText.swift:254 | t\u{2}\(alignments.map(String.init(describing:)).joined(separator: ","))\u{2}\(cells) | kept: passes |
| Jesse/Jesse/Meal.swift:140 | JESSE_MEAL_LOG v1 | kept: passes |
| Jesse/Jesse/Meal.swift:141 | JESSE_MEAL_LOG v2 | kept: passes |
| Jesse/Jesse/FoundationHealthClassifier.swift:18 | true if the message relates to the user's health, fitness, sleep, diet, or exercise; false otherwise | kept: not shown |
| Jesse/Jesse/TodayTabView.swift:187 | Item | kept: passes |
| Jesse/Jesse/TurnWriter.swift:57 | (re-fetch returned nil) — retaining job_id for Re-check, not dropping the reply | kept: passes |
| Jesse/Jesse/TurnWriter.swift:67 | retrying the save only, not re-appending | kept: passes |
| Jesse/Jesse/TurnWriter.swift:72 | still retaining job_id for Re-check | kept: passes |
| Jesse/Jesse/TurnWriter.swift:89 | (no screen text, no spoken text) — surfacing Re-check rather than a blank turn | kept: passes |
| Jesse/Jesse/TurnWriter.swift:140 | reply is shown but unsaved; retaining job_id for Re-check | kept: passes |
| Jesse/Jesse/TurnLiveActivity.swift:19 | Working on it… | kept: passes |
| Jesse/Jesse/CameraPicker.swift:45 | photo-\(formatter.string(from: date)).jpg | kept: passes |
| Jesse/Jesse/CameraPicker.swift:49 | Camera access is off — enable it in Settings to take photos. | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:100 | \(label(metric)) (last \(days) day\(days == 1 ? "" : "s")): | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:101 | \(label(metric)): no data in the requested window | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:103 |  \(day($0.date, timeZone)): \(format(metric, $0.value)) | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:110 | Resting heart rate | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:111 | Heart rate (daily avg) | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:112 | HRV (SDNN) | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:113 | Steps | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:114 | Active energy | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:115 | Body mass | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:116 | Sleep (asleep) | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:117 | VO2 max | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:118 | Workouts | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:125 | \(int(value)) bpm | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:126 | \(int(value)) ms | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:127 | \(int(value)) steps | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:128 | \(int(value)) kcal | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:129 | \(oneDecimal(value)) kg | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:130 | \(int(value)) min | kept: passes |
| Jesse/Jesse/RequestableMetric.swift:131 | \(oneDecimal(value)) ml/kg·min | kept: passes |
| Jesse/Jesse/RecordingRunService.swift:117 | Transcript ready | kept: passes |
| Jesse/Jesse/RecordingRunService.swift:118 | “\(name)” is in the conversation’s composer, not sent. | kept: passes |
| Jesse/Jesse/RecordingRunService.swift:121 | Transcription failed | kept: passes |
| Jesse/Jesse/RecordingRunService.swift:125 | Open Jesse to finish “\(name)” | kept: passes |
| Jesse/Jesse/RecordingRunService.swift:126 | The Studio couldn’t transcribe it, and this iPhone can only read it with Jesse open. | Jesse couldn't transcribe it. This iPhone can, with the app open. |
| Jesse/Jesse/RecordingRunService.swift:182 | Transcribing “\(record.sourceName)” | kept: passes |
| Jesse/Jesse/RecordingRunService.swift:183 | Sending it to the Studio | Sending it to Jesse |
| Jesse/Jesse/WatchRelay.swift:166 | That conversation was deleted. | kept: passes |
| Jesse/Jesse/WatchRelay.swift:200 | Couldn't save the relayed message. | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:541 | \(reasonText(reason)) after \(ms) ms | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:544 | from cache / in \(ms) ms | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:546 | \(achieved) fix, within about \(accuracy), \(how) | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:553 | not attempted — the switch above is off | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:554 | Location Services are off for this device | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:555 | Jesse is not allowed to use your location | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:556 | timed out with no usable fix — nothing is misconfigured | kept: passes |
| Jesse/Jesse/LocationFixPolicy.swift:557 | the phone could not determine a position | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfill.swift:96 | No bridge is configured. | Jesse isn't paired yet. |
| Jesse/Jesse/WorkoutDetailBackfill.swift:98 | Unlock the phone first: Apple Health cannot be read while it is locked. | kept: passes |
| Jesse/Jesse/HealthArchiveSync.swift:271 | rejected \(status) | kept: passes |
| Jesse/Jesse/HealthArchiveSync.swift:305 | \(ns.domain) \(ns.code) | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:11 | From | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:19 | Backfill workout details | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:29 | Sends every workout since the date above, with every figure Jesse reads for it (heart rate, power, splits, elevation, swim detail), to the workout detail log on your Studio. Safe to run again: a workout already there is only rewritten when something changed. Keep Jesse open and the phone unlocked until it finishes. | Sends each workout since this date, with its heart rate, power, splits, elevation and swim detail, to Jesse's workout log. Keep this iPhone unlocked and Jesse open until it finishes. |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:40 | Reading workouts… | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:41 | Read \(read) of \(total). Sent \(c.sent), written \(c.written), unchanged \(c.unchanged). | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:43 | Done. Sent \(c.sent), written \(c.written), unchanged \(c.unchanged). | kept: passes |
| Jesse/Jesse/WorkoutDetailBackfillSection.swift:46 | Stopped: \(why) Sent \(c.sent), written \(c.written), unchanged \(c.unchanged). | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:267 | Share conversation | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:292 | Unfavorite / Favorite | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:334 | Ask Jesse anything about the vault. | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:335 | Tell Jesse something to capture. | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:405 | Working. This model replies all at once. | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:522 | Jump to latest | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:580 | Mode | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:605 | Dismiss | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:637 | Asking about \($0). Send an empty message to have Jesse just read it. | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:638 | This item is attached. Ask about it, or send an empty message to have Jesse just read it. | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:682 | Ask Jesse anything… | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:683 | Tell Jesse something… | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:692 | The Studio can't be reached. Capture to Inbox writes this straight into the vault on this device; Send queues it for Jesse. | Jesse can't be reached. The tray button saves this to your Inbox on this device; Send waits until Jesse is back. |
| Jesse/Jesse/ThreadDetailView.swift:708 | Follow up | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:714 | Cancel | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:798 | Capture to Inbox | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:799 | Writes this straight into the vault's Inbox on this device, without the Studio. | Saves this to your vault's Inbox on this device. |
| Jesse/Jesse/ThreadDetailView.swift:852 | Frugal mode is on | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:853 | Explains what Jesse is doing to use less data. | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:871 | Photo or Image | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:887 | Audio Recording | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:897 | Take Photo | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:905 | Add attachment | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:925 | Remove \(att.filename) | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:947 | Couldn’t load that image. | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:950 | Photo | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:985 | Photo | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:996 | Couldn’t read “\(url.lastPathComponent)”. | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1001 | Document | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1057 | Couldn’t paste that item (images or PDF only). | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1064 | Pasted | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1338 | Not delivered — \($0) / Not delivered | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1345 | Retry | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1350 | Discard | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1387 | Context attached: \(label) | kept: accessibility |
| Jesse/Jesse/ThreadDetailView.swift:1731 | Thinking… \(secs) / Thinking… | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1795 | Effort | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1879 | Thinking | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1913 | clearing a stale effort | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1939 | selecting model \(model.id) | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1949 | selecting effort \(value) on \(model.id) | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1978 | Received | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1985 | Sending | kept: passes |
| Jesse/Jesse/ThreadDetailView.swift:1987 | Received by Jesse. Your message is saved and will be answered even if you leave the app. | kept: passes |
| Jesse/Jesse/SessionDeletion.swift:37 | remote conversation delete failed for \(item.conversationId): \(error.localizedDescription) | kept: passes |
| Jesse/Jesse/RenderProbeReadout.swift:37 | Render probe | kept: accessibility |
| Jesse/Jesse/HealthRelevanceClassifier.swift:47 | rest day / rest days / day off / heart rate | kept: not shown |
| Jesse/Jesse/RunCoordinator.swift:802 | Couldn't save your message — try sending it again. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:894 | Captured to \(write.relativePath), but this conversation couldn't be saved. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:943 | Couldn't save your message — try sending it again. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:1198 | Cancelled before it was delivered. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:1208 | Couldn't send your message. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:1291 | Sorry, that didn't work.  | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:1394 | Jesse never received this. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:2391 | Lost contact with the turn — tap Re-check. | Lost contact with Jesse. Tap Re-check. |
| Jesse/Jesse/RunCoordinator.swift:2427 | This reply has expired — it was held but not picked up in time, and Jesse no longer has it. | This reply has expired. Jesse no longer has it. |
| Jesse/Jesse/RunCoordinator.swift:2707 | Got the reply but couldn't attach it to this thread — tap Re-check. | Got the reply but couldn't add it to this conversation. Tap Re-check. |
| Jesse/Jesse/RunCoordinator.swift:2712 | Jesse's reply came back empty — tap Re-check to fetch it again. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:2744 | Showed the reply, but couldn't save it — tap Re-check. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:2968 | Sorry, that didn't work.  | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:2986 | Sorry, that didn't work yet.  | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:3094 | Ask / Tell | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:3177 | Lost contact with the turn. | Lost contact with Jesse. |
| Jesse/Jesse/RunCoordinator.swift:3209 | Jesse's reply came back empty. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:3211 | Couldn't attach the reply to the conversation. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:3216 | This reply has expired. | kept: passes |
| Jesse/Jesse/RunCoordinator.swift:3218 | The turn was cancelled. | The reply was cancelled. |
| Jesse/Jesse/HealthTabView.swift:96 | Ask about this page | kept: accessibility |
| Jesse/Jesse/HealthTabView.swift:121 | Start new day | kept: accessibility |
| Jesse/Jesse/HealthTabView.swift:126 | Quick log | kept: accessibility |
| Jesse/Jesse/HealthTabView.swift:149 | Dismiss | kept: passes |
| Jesse/Jesse/HealthTabView.swift:163 | Start new day | kept: passes |
| Jesse/Jesse/HealthTabView.swift:167 | Run again / Start new day | kept: passes |
| Jesse/Jesse/HealthTabView.swift:168 | Cancel | kept: passes |
| Jesse/Jesse/HealthTabView.swift:171 | Today's new-day refresh already ran from this device. Run it again? | kept: passes |
| Jesse/Jesse/HealthTabView.swift:172 | Audit yesterday, log your weigh-in, and refresh the dashboard? | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:163 | location: fix failed (reason=\(reason.rawValue)  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:164 | requested=\(precision.rawValue) elapsed_ms=\(Self.ms(elapsed))) | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:179 | location: fix ok (requested=\(precision.rawValue) achieved=\(achieved.rawValue)  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:180 | accuracy_m=\(Int(fix.horizontalAccuracy.rounded()))  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:181 | elapsed_ms=\(Self.ms(elapsed)) cached=\(servedFromCache)) | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:282 | requested=\(precision.rawValue) outcome=\(attempt.reason?.rawValue ?? "none")  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:285 | requested=\(precision.rawValue) outcome=fix  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:286 | accuracy_m=\(Int(fix.horizontalAccuracy.rounded()))  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:287 | met_target=\(attempt.metTarget)  | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:422 | Location Services off (device-wide) | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:425 | While Using the App | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:426 | Always (this app never asks for this) | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:427 | Denied | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:428 | Restricted | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:429 | Not asked yet | kept: passes |
| Jesse/Jesse/LocationContextProvider.swift:430 | Unknown | kept: passes |
| Jesse/Jesse/AppModelContainer.swift:83 | persistent SwiftData store could not be opened — running on a flagged in-memory fallback this session; the on-disk file is left intact and NOT overwritten. Error: \(error) | kept: passes |
| Jesse/Jesse/JesseIntents.swift:87 | Ask Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:90 | Question / What's your question? | kept: passes |
| Jesse/Jesse/JesseIntents.swift:101 | Tell Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:104 | Message / What should I note? | kept: passes |
| Jesse/Jesse/JesseIntents.swift:118 | Talk to Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:153 | Capture to Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:157 | Note / What should I capture? | kept: passes |
| Jesse/Jesse/JesseIntents.swift:164 | There was nothing to capture. | kept: passes |
| Jesse/Jesse/JesseIntents.swift:167 | Captured | kept: passes |
| Jesse/Jesse/JesseIntents.swift:226 | Hey \(.applicationName) | kept: passes |
| Jesse/Jesse/JesseIntents.swift:227 | \(.applicationName) listen | kept: passes |
| Jesse/Jesse/JesseIntents.swift:228 | \(.applicationName) I need you | kept: passes |
| Jesse/Jesse/JesseIntents.swift:229 | \(.applicationName) let's talk | kept: passes |
| Jesse/Jesse/JesseIntents.swift:230 | \(.applicationName) start listening | kept: passes |
| Jesse/Jesse/JesseIntents.swift:232 | Talk to Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:237 | \(.applicationName) check the vault | kept: passes |
| Jesse/Jesse/JesseIntents.swift:238 | \(.applicationName) check my vault | kept: passes |
| Jesse/Jesse/JesseIntents.swift:239 | \(.applicationName) I have a question | kept: passes |
| Jesse/Jesse/JesseIntents.swift:241 | Ask Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:246 | \(.applicationName) update the vault | kept: passes |
| Jesse/Jesse/JesseIntents.swift:247 | \(.applicationName) update my vault | kept: passes |
| Jesse/Jesse/JesseIntents.swift:248 | \(.applicationName) take a note | kept: passes |
| Jesse/Jesse/JesseIntents.swift:250 | Tell Jesse | kept: passes |
| Jesse/Jesse/JesseIntents.swift:259 | Capture to \(.applicationName) | kept: passes |
| Jesse/Jesse/JesseIntents.swift:260 | \(.applicationName) capture this | kept: passes |
| Jesse/Jesse/JesseIntents.swift:262 | Capture to Jesse | kept: passes |
| Jesse/Jesse/ThreadListView.swift:58 | All | kept: passes |
| Jesse/Jesse/ThreadListView.swift:59 | Favorites | kept: passes |
| Jesse/Jesse/ThreadListView.swift:60 | Watch | kept: passes |
| Jesse/Jesse/ThreadListView.swift:61 | Auto | kept: passes |
| Jesse/Jesse/ThreadListView.swift:62 | Archived | kept: passes |
| Jesse/Jesse/ThreadListView.swift:175 | Filter | kept: passes |
| Jesse/Jesse/ThreadListView.swift:193 | Jesse | kept: passes |
| Jesse/Jesse/ThreadListView.swift:236 | New conversation | kept: accessibility |
| Jesse/Jesse/ThreadListView.swift:240 | Settings | kept: accessibility |
| Jesse/Jesse/ThreadListView.swift:249 | Cancel | kept: passes |
| Jesse/Jesse/ThreadListView.swift:289 | Can’t reach your Jesse bridge — check that your Mac is on and connected. | Can't reach Jesse. Check that your Mac is on and connected. |
| Jesse/Jesse/ThreadListView.swift:310 | Pair with your Jesse bridge | Pair with Jesse |
| Jesse/Jesse/ThreadListView.swift:312 | Jesse runs on your Mac. Scan the pairing code it prints on startup to connect — your first message needs a paired bridge. | Scan the pairing code Jesse shows on your Mac when it starts. |
| Jesse/Jesse/ThreadListView.swift:318 | Scan to pair | kept: passes |
| Jesse/Jesse/ThreadListView.swift:324 | No conversations yet | kept: passes |
| Jesse/Jesse/ThreadListView.swift:326 | Tap + to start one. | kept: passes |
| Jesse/Jesse/ThreadListView.swift:335 | No watch conversations yet | kept: passes |
| Jesse/Jesse/ThreadListView.swift:337 | Turns relayed from your Apple Watch will appear here. | Messages you send from your Apple Watch appear here. |
| Jesse/Jesse/ThreadListView.swift:341 | No automatic conversations yet | kept: passes |
| Jesse/Jesse/ThreadListView.swift:343 | When a new weigh-in or workout lands in Apple Health, the turn that logs it will appear here. | When a new weigh-in or workout reaches Apple Health, the conversation that logs it appears here. |
| Jesse/Jesse/ThreadListView.swift:347 | No archived conversations | kept: passes |
| Jesse/Jesse/ThreadListView.swift:349 | Swipe a conversation and tap Archive to hide it from your list. Archived conversations stay here until you restore them, and never leave this device. | Swipe a conversation and tap Archive to hide it from your list. It stays here until you restore it. |
| Jesse/Jesse/ThreadListView.swift:353 | No favorites yet | kept: passes |
| Jesse/Jesse/ThreadListView.swift:355 | Swipe a conversation and tap Favorite to star it. | kept: passes |
| Jesse/Jesse/ThreadListView.swift:427 | \(header.title), \(header.summary) | kept: accessibility |
| Jesse/Jesse/ThreadListView.swift:460 | Unfavorite / Favorite | kept: passes |
| Jesse/Jesse/ThreadListView.swift:468 | Unarchive / Archive | kept: passes |
| Jesse/Jesse/ThreadListView.swift:477 | Mark as Read / Mark as Unread | kept: passes |
| Jesse/Jesse/ThreadListView.swift:484 | Unfavorite / Favorite | kept: passes |
| Jesse/Jesse/ThreadListView.swift:488 | Unarchive / Archive | kept: passes |
| Jesse/Jesse/ThreadListView.swift:492 | Mark as Read / Mark as Unread | kept: passes |
| Jesse/Jesse/ThreadListView.swift:914 | Unread reply | kept: accessibility |
| Jesse/Jesse/ThreadListView.swift:921 | Favorite | kept: accessibility |
| Jesse/Jesse/ThreadListView.swift:944 | Undelivered message | kept: accessibility |
| Jesse/Jesse/ContentView.swift:91 | Select a conversation | kept: passes |
| Jesse/Jesse/ContentView.swift:93 | Choose a conversation from the list, or tap the compose button to start a new one. | kept: passes |
| Jesse/Jesse/ContentView.swift:176 | Can't open that note | kept: passes |
| Jesse/Jesse/ContentView.swift:213 | Speak your request — I'll stop when you pause. | kept: passes |
| Jesse/Jesse/ContentView.swift:218 | Cancel | kept: passes |
| Jesse/Jesse/ContentView.swift:220 | Stop | kept: passes |
| Jesse/Jesse/ContentView.swift:286 | tap did not resolve a thread (job=\(tap.jobId ?? "-") conversation=\(tap.conversationId ?? "-")) — showing the thread list | kept: passes |
| Jesse/Jesse/ContentView.swift:515 | None yet this run | (removed) |
| Jesse/Jesse/ContentView.swift:541 | Laptop (tailnet) | Connection |
| Jesse/Jesse/ContentView.swift:542 | host — name or 100.x IP | kept: field |
| Jesse/Jesse/ContentView.swift:545 | port | kept: field |
| Jesse/Jesse/ContentView.swift:548 | Auth | kept: passes |
| Jesse/Jesse/ContentView.swift:549 | bearer token | kept: field |
| Jesse/Jesse/ContentView.swift:556 | Scan to pair | kept: passes |
| Jesse/Jesse/ContentView.swift:571 | host — name or 100.x IP | kept: field |
| Jesse/Jesse/ContentView.swift:574 | port | kept: field |
| Jesse/Jesse/ContentView.swift:576 | sentinel token | kept: field |
| Jesse/Jesse/ContentView.swift:578 | Sentinel | Bridge ops |
| Jesse/Jesse/ContentView.swift:580 | The sentinel is a second process on the laptop, on its own port and its own token, that watches the bridge and can restart it. A pairing QR from a bridge that has one fills these in for you. Leave them blank if you don't run one — everything else works the same. | Lets Bridge ops check on Jesse and restart it. If your pairing code includes these, scanning fills them in; otherwise leave them blank. |
| Jesse/Jesse/ContentView.swift:587 | Bridge ops | kept: exempt |
| Jesse/Jesse/ContentView.swift:592 | Away mode | kept: passes |
| Jesse/Jesse/ContentView.swift:595 | Operations | kept: passes |
| Jesse/Jesse/ContentView.swift:597 | Ops shows the laptop's health and the buttons that act on it, and leads to the schedule. Away mode tells the bridge which zone to derive dates in while you're travelling. | Bridge ops shows whether Jesse is healthy and holds its schedule. Away mode sets the time zone Jesse uses for dates while you travel. |
| Jesse/Jesse/ContentView.swift:601 | Status | kept: passes |
| Jesse/Jesse/ContentView.swift:606 | Pick a different folder / Pick the vault folder | kept: passes |
| Jesse/Jesse/ContentView.swift:614 | Forget this folder | kept: passes |
| Jesse/Jesse/ContentView.swift:618 | Answer lookups on the device when offline | kept: passes |
| Jesse/Jesse/ContentView.swift:634 | Vault diagnostics | kept: passes |
| Jesse/Jesse/ContentView.swift:642 | Vault folder | kept: passes |
| Jesse/Jesse/ContentView.swift:644 | Points Jesse at the Obsidian copy of your vault on this iPhone, so notes can be read when the bridge can't be reached. Pick On My iPhone › Obsidian › your vault. Jesse keeps the folder across restarts, reads your notes, and writes nothing except the one line the diagnostics screen's Append button adds under Inbox/. | Lets this iPhone open your notes when Jesse can't be reached. Pick On My iPhone › Obsidian › your vault. |
| Jesse/Jesse/ContentView.swift:655 | Load defaults from bridge | Load defaults |
| Jesse/Jesse/ContentView.swift:659 | Contacting the bridge… | Loading defaults… |
| Jesse/Jesse/ContentView.swift:667 | Prompt customization | kept: passes |
| Jesse/Jesse/ContentView.swift:669 | Customize how Ask and Tell wrap your message before Jesse sees it. An empty field uses the bridge's built-in default. | Changes the instructions Jesse adds to your Ask and Tell messages. An empty field uses the default. |
| Jesse/Jesse/ContentView.swift:674 | Reset to default | kept: passes |
| Jesse/Jesse/ContentView.swift:677 | Ask Jesse prompt | kept: passes |
| Jesse/Jesse/ContentView.swift:681 | Customizes how an “Ask” wraps your message — the framing that follows the safety floor below. Leave empty to use the bridge default. | Added to each Ask message, after the safety floor below. Leave empty to use the default. |
| Jesse/Jesse/ContentView.swift:688 | Reset to default | kept: passes |
| Jesse/Jesse/ContentView.swift:691 | Tell Jesse prompt | kept: passes |
| Jesse/Jesse/ContentView.swift:693 | Customizes how a “Tell” wraps your message — the framing that follows the safety floor below. Leave empty to use the bridge default. | Added to each Tell message, after the safety floor below. Leave empty to use the default. |
| Jesse/Jesse/ContentView.swift:701 | Frugal on cellular | Use less data on every network |
| Jesse/Jesse/ContentView.swift:703 | Data | kept: passes |
| Jesse/Jesse/ContentView.swift:705 | Jesse already does this by itself on cellular and in Low Data Mode: photos are sent smaller, it checks for the reply less often, and it reuses the health summary it already has instead of fetching a new one. Turn this on to do the same on every network. Nothing is ever refused — sending, replies and the day file all work exactly the same, they just cost less. | Sends smaller photos, checks for replies less often and reuses the last health summary. Jesse already does this on cellular and in Low Data Mode. |
| Jesse/Jesse/ContentView.swift:709 | Smart search expansion | Search related words |
| Jesse/Jesse/ContentView.swift:711 | Search | kept: passes |
| Jesse/Jesse/ContentView.swift:720 | When on, search also finds conversations that match synonyms or rephrasings of your words, using Apple Intelligence entirely on-device. Off uses exact word matching only. Requires a device with Apple Intelligence; otherwise search works the same as off. | Also finds conversations that use other words for what you typed. Apple Intelligence does this on this iPhone; nothing leaves it. |
| Jesse/Jesse/ContentView.swift:725 | Attach health context | kept: passes |
| Jesse/Jesse/ContentView.swift:733 | Write meals to Apple Health | kept: passes |
| Jesse/Jesse/ContentView.swift:738 | Connect Apple Health | kept: passes |
| Jesse/Jesse/ContentView.swift:742 | Requesting access… | kept: passes |
| Jesse/Jesse/ContentView.swift:745 | Health write access is off. Turn on Nutrition for Jesse in the Health app › Sharing to log meals here. | kept: passes |
| Jesse/Jesse/ContentView.swift:750 | Apple Health | kept: passes |
| Jesse/Jesse/ContentView.swift:752 | Jesse attaches a compact summary of your recent Apple Health — last night’s sleep, resting heart rate and other daily vitals, plus your recent workouts — so you can ask it to log one (“Log my swim”) or reflect on how you’re doing. With “Write meals” on, meals you log (“log lunch: …”) are also saved to Health as nutrition entries. Nothing is read or written until you connect, and you can turn either off anytime. | Sends your recent sleep, vitals and workouts to Jesse with messages about your health, and logs each new weigh-in and workout. |
| Jesse/Jesse/ContentView.swift:771 | Attach location context | kept: passes |
| Jesse/Jesse/ContentView.swift:776 | Allow location while using Jesse | kept: passes |
| Jesse/Jesse/ContentView.swift:780 | Requesting access… | kept: passes |
| Jesse/Jesse/ContentView.swift:783 | Location access is off. Turn on “While Using the App” for Jesse in Settings › Privacy & Security › Location Services to use this. | kept: passes |
| Jesse/Jesse/ContentView.swift:797 | Permission | (row shown only when its value is not the normal one) |
| Jesse/Jesse/ContentView.swift:798 | Full accuracy / Granted / Reduced | (row shown only when its value is not the normal one) |
| Jesse/Jesse/ContentView.swift:799 | Last attempt | (row shown only when its value is not the normal one) |
| Jesse/Jesse/ContentView.swift:801 | Location | kept: passes |
| Jesse/Jesse/ContentView.swift:803 | With this on, Jesse attaches where you are — the neighbourhood, town and postcode, never your street address — on turns that ask about here, nearby, or how far something is. Both this switch and the system permission have to be on, nothing is read on any other turn, and your location is never saved: it goes out with that one message and is gone. Off by default. | Sends your neighbourhood, town and postcode, never your street address, to Jesse with messages that ask about here, nearby or distance. |
| Jesse/Jesse/ContentView.swift:808 | App | kept: passes |
| Jesse/Jesse/ContentView.swift:809 | Bridge | kept: exempt |
| Jesse/Jesse/ContentView.swift:815 | Your bridge is out of date — this app expects bridge \(BridgeCompatibility.minimumBridgeVersion) or newer, but it’s \(bridgeVersion ?? "unknown"). Some newer features may not work until you update the bridge. | Update the bridge to \(BridgeCompatibility.minimumBridgeVersion) or newer; it is \(bridgeVersion ?? "unknown"). Some features won't work until then. |
| Jesse/Jesse/ContentView.swift:823 | Version | kept: passes |
| Jesse/Jesse/ContentView.swift:825 | The bridge version updates when you load defaults or reopen Settings while connected. | (removed) |
| Jesse/Jesse/ContentView.swift:828 | Settings | kept: passes |
| Jesse/Jesse/ContentView.swift:831 | Save | kept: passes |
| Jesse/Jesse/ContentView.swift:856 | Your token couldn’t be saved to this iPhone’s Keychain, so pairing didn’t finish. Nothing was changed — please tap Save again. | Couldn't save the token on this iPhone, so nothing changed. Tap Save again. |
| Jesse/Jesse/ContentView.swift:861 | Cancel | kept: passes |
| Jesse/Jesse/ContentView.swift:901 | That folder couldn't be saved: \(error.localizedDescription) | kept: passes |
| Jesse/Jesse/ContentView.swift:1013 | Couldn’t load defaults — connect to the bridge first. (\(detail)) | Couldn't load the defaults. \(detail) |
| Jesse/Jesse/ContentView.swift:1062 | Loading models… | kept: passes |
| Jesse/Jesse/ContentView.swift:1067 | Load models from bridge | Load models |
| Jesse/Jesse/ContentView.swift:1076 | Default model for new conversations | kept: passes |
| Jesse/Jesse/ContentView.swift:1078 | Sets which model NEW conversations on this device start on (and the sub-agents it runs). Each conversation keeps its own choice — change it from the picker inside a conversation — and this is per device, so your phone and Mac can differ. The cheap background helpers — titles, diet logging, vault lookups — are unaffected. A non-default model can read your vault but not write it until you enable writes for it. Only models the bridge has configured are listed; one that is unreachable is shown disabled. | The model new conversations on this iPhone start with. To change one conversation's model, use the picker inside it. |
| Jesse/Jesse/ContentView.swift:1131 | Refresh | kept: passes |
| Jesse/Jesse/ContentView.swift:1135 | Usage | kept: passes |
| Jesse/Jesse/ContentView.swift:1137 | What each account behind these models has left. Claude and ChatGPT show their plan windows; Fireworks shows this month's spend, because it has no balance to read. The bridge asks each provider at most every couple of minutes. | What each model account has left. Fireworks shows this month's spend instead. |
| Jesse/Jesse/ContentView.swift:1170 | can write the vault | kept: passes |
| Jesse/Jesse/ContentView.swift:1176 | What each model may do | kept: passes |
| Jesse/Jesse/ContentView.swift:1178 | Set by the bridge's config (each model's level), not from this app. A model below “write” can answer questions but cannot change your vault. | Set on the bridge, not in this app. A model that can't write the vault can still answer questions. |
| Jesse/Jesse/ContentView.swift:1244 | Editing the floor can weaken Jesse’s safety guardrail. Only change it if you understand the risk — Jesse always prepends this text to every turn. | Editing this can weaken Jesse's safety rules. Jesse puts it at the start of every message. |
| Jesse/Jesse/ContentView.swift:1249 | Reset to recommended default | kept: passes |
| Jesse/Jesse/ContentView.swift:1254 | Lock | kept: passes |
| Jesse/Jesse/ContentView.swift:1257 | Recommended safety floor — locked | kept: passes |
| Jesse/Jesse/ContentView.swift:1262 | Customized — differs from recommended | kept: passes |
| Jesse/Jesse/ContentView.swift:1269 | Unlock to edit (not recommended) | kept: passes |
| Jesse/Jesse/ContentView.swift:1273 | Ask safety floor / Tell safety floor | kept: passes |
| Jesse/Jesse/ContentView.swift:1275 | Always prepended to every turn — Jesse leads with this. Unlock only to customize its wording; an empty editor uses the recommended default (it can’t be removed). | Jesse puts this at the start of every message. An empty editor uses the recommended text; it can't be removed. |
| Jesse/Jesse/ContentView.swift:1368 | None yet this run | (removed) |
| Jesse/Jesse/ContentView.swift:1387 | That QR isn't a Jesse pairing code. | kept: passes |
| Jesse/Jesse/ContentView.swift:1396 | Scan to pair | kept: passes |
| Jesse/Jesse/ContentView.swift:1400 | Cancel | kept: passes |
| Jesse/Jesse/RootTabView.swift:38 | Chats | kept: passes |
| Jesse/Jesse/RootTabView.swift:39 | Health | kept: passes |
| Jesse/Jesse/RootTabView.swift:40 | Today | kept: passes |
| Jesse/Jesse/RootTabView.swift:41 | Vault | kept: passes |
| Jesse/Jesse/RootTabView.swift:586 | Couldn’t open your saved conversations | kept: passes |
| Jesse/Jesse/RootTabView.swift:588 | Your history is safe on disk and wasn’t changed. This session won’t be saved — reopen the app to try again. | kept: passes |
| Jesse/Jesse/RootTabView.swift:607 | Store error | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:11 | Health archive | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:13 | Last sync | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:18 | Last error | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:26 | Start backfill | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:31 | Copies every Apple Health sample Jesse can read, every workout and every workout route to the archive on your Studio. The first backfill reads your whole history: start it with the phone unlocked and on a charger, and keep Jesse open until it finishes. After that, new data follows on its own. | Copies your Apple Health data, workouts and routes to Jesse's archive. Keep this iPhone unlocked and charging, with Jesse open, until the first backfill finishes. |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:37 | Off | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:38 | Not configured on the bridge | Not set up on the bridge |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:39 | Up to date | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:42 | Backfilling: \(sent) sent, \(done) of \(total) types done | kept: passes |
| Jesse/Jesse/HealthArchiveSettingsSection.swift:43 | Backfill incomplete: \(done) of \(total) types done | kept: passes |
| Jesse/JesseMac/MacNotifications.swift:29 | Jesse replied | kept: passes |
| Jesse/JesseMac/MacConversationCommands.swift:72 | Conversations | kept: passes |
| Jesse/JesseMac/MacConversationCommands.swift:81 | Search Notes / Search Conversations | kept: passes |
| Jesse/JesseMac/MacConversationCommands.swift:94 | New Chat | kept: passes |
| Jesse/JesseMac/MacConversationCommands.swift:96 | Refresh | kept: passes |
| Jesse/JesseMac/MacConversationCommands.swift:102 | Show Favorites | kept: passes |
| Jesse/JesseMac/MacConversationCommands.swift:111 | Unarchive Selected / Archive Selected | kept: passes |
| Jesse/JesseMac/MacRootView.swift:89 | Chats | kept: passes |
| Jesse/JesseMac/MacRootView.swift:98 | Today | kept: passes |
| Jesse/JesseMac/MacRootView.swift:101 | Health | kept: passes |
| Jesse/JesseMac/MacRootView.swift:109 | Vault | kept: passes |
| Jesse/JesseMac/MacRootView.swift:425 | Jesse | kept: passes |
| Jesse/JesseMac/MacRootView.swift:444 | Refresh | kept: passes |
| Jesse/JesseMac/MacRootView.swift:460 | Run the full start of day routine | kept: passes |
| Jesse/JesseMac/MacRootView.swift:462 | New Chat | kept: passes |
| Jesse/JesseMac/MacRootView.swift:473 | Cancel | kept: passes |
| Jesse/JesseMac/MacRootView.swift:541 | Scope | kept: passes |
| Jesse/JesseMac/MacRootView.swift:542 | All | kept: passes |
| Jesse/JesseMac/MacRootView.swift:543 | Favorites | kept: passes |
| Jesse/JesseMac/MacRootView.swift:544 | Archived | kept: passes |
| Jesse/JesseMac/MacRootView.swift:557 | No conversations yet | kept: passes |
| Jesse/JesseMac/MacRootView.swift:560 | Start one with the compose button, or pull your phone’s threads with Refresh. | Start one with the compose button, or pull your phone’s conversations with Refresh. |
| Jesse/JesseMac/MacRootView.swift:561 | Connect to your bridge in Settings to begin. | Pair with Jesse in Settings to begin. |
| Jesse/JesseMac/MacRootView.swift:568 | No favorites yet | kept: passes |
| Jesse/JesseMac/MacRootView.swift:570 | Star a conversation to keep it here. | kept: passes |
| Jesse/JesseMac/MacRootView.swift:573 | No archived conversations | kept: passes |
| Jesse/JesseMac/MacRootView.swift:575 | Archive a conversation to hide it from your list. It stays here until you restore it, and never leaves this Mac. | Archive a conversation to hide it from your list. It stays here until you restore it. |
| Jesse/JesseMac/MacRootView.swift:592 | Unfavorite / Favorite | kept: passes |
| Jesse/JesseMac/MacRootView.swift:596 | Unarchive / Archive | kept: passes |
| Jesse/JesseMac/MacRootView.swift:603 | Mark as Read / Mark as Unread | kept: passes |
| Jesse/JesseMac/MacRootView.swift:608 | Delete | kept: passes |
| Jesse/JesseMac/MacRootView.swift:613 | Unfavorite / Favorite | kept: passes |
| Jesse/JesseMac/MacRootView.swift:623 | Unarchive / Archive | kept: passes |
| Jesse/JesseMac/MacRootView.swift:650 | \(header.title), \(header.summary) | kept: accessibility |
| Jesse/JesseMac/MacRootView.swift:762 | Unread reply | kept: accessibility |
| Jesse/JesseMac/MacRootView.swift:797 | Unfavorite / Favorite | kept: passes |
| Jesse/JesseMac/MacRootView.swift:798 | Unfavorite / Favorite | kept: accessibility |
| Jesse/JesseMac/MacRootView.swift:813 | Jesse for Mac | kept: passes |
| Jesse/JesseMac/MacRootView.swift:815 | Pick a conversation, or start a new one with ⌘N. | kept: passes |
| Jesse/JesseMac/MacRootView.swift:818 | Connect to your bridge to begin. | Pair with Jesse to begin. |
| Jesse/JesseMac/MacRootView.swift:819 | Open Settings | kept: passes |
| Jesse/JesseMac/MacRootView.swift:832 | Couldn’t open your saved conversations | kept: passes |
| Jesse/JesseMac/MacRootView.swift:833 | This session won’t be saved. Your on-disk data wasn’t changed — relaunch to retry. | kept: passes |
| Jesse/JesseMac/MacDocumentText.swift:428 | Show all (\(fold.lineCount) lines) | kept: passes |
| Jesse/JesseMac/MacDocumentText.swift:432 | Shows the rest of this message | kept: accessibility |
| Jesse/JesseMac/MacAskSheet.swift:19 | Done | kept: passes |
| Jesse/JesseMac/MacTurnArtifactsView.swift:81 | No longer available on the bridge | No longer available |
| Jesse/JesseMac/MacTurnArtifactsView.swift:87 | Try again | kept: passes |
| Jesse/JesseMac/MacTurnArtifactsView.swift:132 | Quick Look | kept: passes |
| Jesse/JesseMac/MacTurnArtifactsView.swift:133 | Reveal in Finder | kept: passes |
| Jesse/JesseMac/MacTurnArtifactsView.swift:136 | Save As… | kept: passes |
| Jesse/JesseMac/MacTurnArtifactsView.swift:185 | \(artifact.filename), \(subtitle) | kept: accessibility |
| Jesse/JesseMac/MacTurnArtifactsView.swift:220 | Done | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:67 | Bridge Connection | Connection |
| Jesse/JesseMac/MacSettingsView.swift:74 | Ops | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:79 | Away mode | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:86 | Host / studio.tailnet.ts.net or 100.x.y.z | kept: field |
| Jesse/JesseMac/MacSettingsView.swift:87 | Port | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:88 | Bearer token | kept: field |
| Jesse/JesseMac/MacSettingsView.swift:90 | Manual | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:92 | The bridge runs on the Studio over your tailnet. Paste the host and the shared bearer token. | (removed) |
| Jesse/JesseMac/MacSettingsView.swift:98 | jesse://pair?url=…&token=… | kept: field |
| Jesse/JesseMac/MacSettingsView.swift:99 | Apply | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:103 | Pairing link | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:105 | Paste a jesse://pair link to fill the fields above. | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:110 | Host | kept: field |
| Jesse/JesseMac/MacSettingsView.swift:111 | usually the same host as the bridge | kept: exempt |
| Jesse/JesseMac/MacSettingsView.swift:112 | Port | kept: field |
| Jesse/JesseMac/MacSettingsView.swift:114 | Sentinel token | kept: field |
| Jesse/JesseMac/MacSettingsView.swift:116 | Sentinel | Bridge ops |
| Jesse/JesseMac/MacSettingsView.swift:118 | A second process on the Studio, on its own port and its own token, that watches the bridge and can restart it. A pairing link from a bridge that has one fills these in. Leave blank if you don't run one. | Lets Bridge ops check on Jesse and restart it. If your pairing link includes these, applying it fills them in; otherwise leave them blank. |
| Jesse/JesseMac/MacSettingsView.swift:123 | Smart search (on-device) | Search related words |
| Jesse/JesseMac/MacSettingsView.swift:125 | Search | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:134 | Widens sidebar search with related terms suggested by the on-device model. Everything stays on this Mac; turn it off to match only what you type. | Also finds conversations that use other words for what you typed. Apple Intelligence does this on this Mac; nothing leaves it. |
| Jesse/JesseMac/MacSettingsView.swift:150 | Cancel | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:151 | Save | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:179 | Done | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:195 | Status | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:197 | Pick a different folder… / Pick the vault folder… | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:201 | Forget | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:207 | Diagnostics | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:209 | Answer lookups on the device when offline | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:226 | Vault folder | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:228 | Points Jesse at the Obsidian copy of your vault on this Mac, so notes can be read when the bridge can't be reached. Jesse keeps the folder across restarts, reads your notes, and writes nothing except the one line the diagnostics screen's Append button adds under Inbox/. | Lets this Mac open your notes when Jesse can't be reached. |
| Jesse/JesseMac/MacSettingsView.swift:239 | Use this folder | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:240 | Choose the Obsidian vault folder. | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:247 | That folder couldn't be saved: \(error.localizedDescription) | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:290 | Loading models… | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:296 | Default model for new conversations | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:298 | Sets which model NEW conversations on this Mac start on. Each conversation keeps its own choice — change it from the picker inside a conversation — and this is per device, so your Mac and phone can differ. The background helpers (titles, diet, vault lookups) are unaffected. A non-default model reads your vault but can't write it until you enable writes for it. Only models the bridge has configured are listed; one that is unreachable is shown disabled. | The model new conversations on this Mac start with. To change one conversation's model, use the picker inside it. |
| Jesse/JesseMac/MacSettingsView.swift:336 | Refresh | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:340 | Usage | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:342 | What each account behind these models has left. Claude and ChatGPT show their plan windows; Fireworks shows this month's spend, because it has no balance to read. The bridge asks each provider at most every couple of minutes. | What each model account has left. Fireworks shows this month's spend instead. |
| Jesse/JesseMac/MacSettingsView.swift:374 | can write the vault | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:380 | What each model may do | kept: passes |
| Jesse/JesseMac/MacSettingsView.swift:382 | Set by the bridge's config (each model's `level`), not from this app. A model below “write” can answer questions but cannot change your vault. | Set on the bridge, not in this app. A model that can't write the vault can still answer questions. |
| Jesse/JesseMac/JesseMacApp.swift:154 | Can't open that note | kept: passes |
| Jesse/JesseMac/JesseMacApp.swift:182 | Ops | kept: passes |
| Jesse/JesseMac/JesseMacApp.swift:198 | Bridge Ops | kept: exempt |
| Jesse/JesseMac/JesseMacApp.swift:206 | Away Mode | kept: passes |
| Jesse/JesseMac/JesseMacApp.swift:239 | Jesse replied | kept: passes |
| Jesse/JesseMac/JesseMacApp.swift:260 | Bridge Ops… | kept: exempt |
| Jesse/JesseMac/JesseMacApp.swift:262 | Away Mode… | kept: passes |
| Jesse/JesseMac/MacStore.swift:557 | Captured to \(write.relativePath), but this conversation couldn't be saved. | kept: passes |
| Jesse/JesseMac/MacStore.swift:735 | Couldn't save your message — try sending it again. | kept: passes |
| Jesse/JesseMac/MacStore.swift:1038 | That reply is no longer available on the bridge. | That reply is no longer available. |
| Jesse/JesseMac/MacStore.swift:1050 | Still waiting on the bridge. The reply will appear when this conversation next syncs. | Still waiting for Jesse. The reply appears when this conversation next syncs. |
| Jesse/JesseMac/MacStore.swift:1510 | Set the bridge address and token in Settings first. | Set the host and token in Settings first. |
| Jesse/JesseMac/MacStore.swift:1512 | That conversation is no longer on the bridge. | Jesse no longer has that conversation. |
| Jesse/JesseMac/MacStore.swift:1514 | The bridge returned an error (HTTP \(code)). | Jesse returned an error (HTTP \(code)). |
| Jesse/JesseMac/MacStore.swift:1516 | The bridge sent a response the app couldn’t read. | Jesse sent a reply this app couldn't read. |
| Jesse/JesseMac/MacStore.swift:1520 | Couldn’t reach the bridge. | Couldn't reach Jesse. |
| Jesse/JesseMac/MacTodayView.swift:177 | Settings | kept: passes |
| Jesse/JesseMac/MacTodayView.swift:179 | Pair with your bridge, or change the connection | Pair with Jesse, or change the connection |
| Jesse/JesseMac/MacTodayView.swift:183 | Refresh | kept: passes |
| Jesse/JesseMac/MacTodayView.swift:186 | Re-read today's day file | kept: passes |
| Jesse/JesseMac/MacTodayView.swift:195 | Item | kept: passes |
| Jesse/JesseMac/MacTodayView.swift:383 | Done | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:85 | Ask | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:87 | Ask Jesse about this page | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:92 | Settings | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:94 | Pair with your bridge, or change the connection | Pair with Jesse, or change the connection |
| Jesse/JesseMac/MacHealthView.swift:98 | Start new day | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:100 | Start a new health day | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:109 | Refresh | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:112 | Refresh the day on screen | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:119 | Start new day | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:120 | Start new day | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:121 | Cancel | kept: passes |
| Jesse/JesseMac/MacHealthView.swift:123 | Audit yesterday, log your weigh-in, and refresh the dashboard? | kept: passes |
| Jesse/JesseMac/MacSendGate.swift:32 | A reply is still coming in this conversation. | kept: passes |
| Jesse/JesseMac/MacSendGate.swift:34 | This Mac isn't paired with the bridge — pair it in Settings. | This Mac isn't paired with Jesse. Pair it in Settings. |
| Jesse/JesseMac/MacCaptureOfferNotice.swift:24 | The Studio can't be reached. Capture to Inbox writes this straight into the vault on this Mac. | Jesse can't be reached. Capture to Inbox saves this to your vault on this Mac. |
| Jesse/JesseMac/MacThreadDetailView.swift:236 | Not yet started | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:361 | Dismiss | kept: accessibility |
| Jesse/JesseMac/MacThreadDetailView.swift:395 | Asking about \($0). Send an empty message to have Jesse just read it. | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:396 | This item is attached. Ask about it, or send an empty message to have Jesse just read it. | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:469 | Capture to Inbox | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:473 | Writes this straight into the vault's Inbox on this Mac, without the Studio | Saves this to your vault's Inbox on this Mac |
| Jesse/JesseMac/MacThreadDetailView.swift:547 | Photo or Image… | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:557 | From Photos… | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:562 | Audio Recording… | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:575 | Attach a photo, an image or a document, or transcribe a recording into this message | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:576 | Add attachment | kept: accessibility |
| Jesse/JesseMac/MacThreadDetailView.swift:598 | Couldn’t attach “\($0)” (\(kinds) only). | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:599 | Couldn’t paste that item (\(kinds) only). | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:602 | Pasted | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:618 | Couldn’t read “\(url.lastPathComponent)”. | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:623 | Document | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:636 | Couldn’t load that image. | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:639 | Photo | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:729 | Message Jesse… | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:793 | Effort | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:807 | The model this conversation will use. The full list is still loading. | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:835 | \(row.title) · \(subtitle) | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:839 | \(row.title) · \(subtitle) | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:872 | Thinking | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:1208 | Received | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:1215 | Sending | kept: passes |
| Jesse/JesseMac/MacThreadDetailView.swift:1217 | Received by Jesse. Your message is saved and will be answered even if you close this window. | kept: passes |
| Jesse/JesseMac/MacAttachmentReader.swift:181 | \(stem.isEmpty ? base : stem).\(ext) | kept: passes |
| Jesse/JesseMac/MacTurnAttachmentsView.swift:101 | Remove \(att.filename) | kept: accessibility |
| Jesse/JesseWatch/WatchAudioRecorder.swift:31 | Microphone access is off for Jesse. | kept: passes |
| Jesse/JesseWatch/WatchAudioRecorder.swift:79 | The recorder wouldn't start. | kept: passes |
| Jesse/JesseWatch/WatchAudioRecorder.swift:121 | No recording was made. | kept: passes |
| Jesse/JesseWatch/WatchContentView.swift:15 | Ask / Tell | kept: passes |
| Jesse/JesseWatch/WatchContentView.swift:63 | Tap to talk | kept: passes |
| Jesse/JesseWatch/WatchContentView.swift:67 | Jesse is thinking… | kept: passes |
| Jesse/JesseWatch/WatchContentView.swift:74 | Received | kept: passes |
| Jesse/JesseWatch/WatchContentView.swift:77 | Received by Jesse. Your message is saved and will be answered. | kept: accessibility |
| Jesse/JesseWatch/WatchContentView.swift:79 | Will send when your phone is reachable. | kept: passes |
| Jesse/JesseWatch/WatchContentView.swift:99 | Open on your phone to view. | kept: passes |
| Jesse/JesseWatch/WatchConnectivityClient.swift:138 | Couldn't stage the recording to send. | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:34 | Today | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:66 | Waiting for your phone | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:81 | Double tap to check off | kept: accessibility |
| Jesse/JesseWatch/WatchTodayView.swift:106 | Not done | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:107 | Done | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:108 | Checked off, sending | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:109 | Checked off, waiting for your phone | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:110 | Done, confirmed by your phone | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:123 | \(model.moreOnPhone) more on your phone | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:126 | \(model.doneCount) done today | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:140 | From \($0) / Out of date | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:144 | Open Jesse on your phone to refresh. | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:153 | No day yet | kept: passes |
| Jesse/JesseWatch/WatchTodayView.swift:155 | Open Jesse on your phone and your day will appear here. | kept: passes |
| Jesse/JesseShareAudio/ShareAudioViewController.swift:42 | Sending to Jesse… | kept: passes |
| Jesse/JesseShareAudio/ShareAudioViewController.swift:98 | Recording | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:81 | Today | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:82 | How much Do Now work is left, and what's at the top of it. | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:116 | Nothing waiting. | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:132 | Out of date | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:133 | 1 to do now / \(entry.count) to do now | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:137 | Jesse: out of date | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:138 | Jesse: \(entry.count) to do | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:139 | \(entry.count) · \(lead) | kept: passes |
| Jesse/JesseWatchWidgets/JesseTodayComplication.swift:143 | Out of date / \(entry.count) to do now | kept: passes |
| Jesse/JesseShared/WatchTalkModel.swift:115 | I didn't catch anything — tap to try again. | kept: passes |
| Jesse/JesseShared/WatchTalkModel.swift:126 | Couldn't record: \(error.localizedDescription) | kept: passes |
| Jesse/JesseShared/WatchTalkModel.swift:154 | Something went wrong. | kept: passes |
| JesseKit/Sources/JesseCore/TodayPrompts.swift:83 | {Owner}'s message: | kept: passes |
| JesseKit/Sources/JesseCore/TodayPrompts.swift:166 | \($0.offset + 1). \($0.element) | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:798 | “\(name)” was still being transcribed when you left this conversation.  | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:799 | Its audio has already been deleted, so the transcript isn’t coming —  | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:800 | attach the recording again to read it. | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:804 | \(label) is no longer attached, so this message will be sent on its own. | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:812 | The file you attached isn’t here any more — attach it again  | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:813 | before sending. | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:814 | The \(snapshot.lostFiles) files you attached aren’t here any  | kept: passes |
| JesseKit/Sources/JesseCore/ComposerDraftStore.swift:815 | more — attach them again before sending. | kept: passes |
| JesseKit/Sources/JesseCore/Models.swift:750 | Image attachment: \(filename) | kept: passes |
| JesseKit/Sources/JesseCore/Models.swift:751 | PDF attachment: \(filename) | kept: passes |
| JesseKit/Sources/JesseCore/Models.swift:752 | Document attachment: \(filename) | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:108 | Checked off | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:110 | Not today | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:111 | Brought back | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:112 | Moved | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:113 | Quick log | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:114 | Start new day | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:115 | Process updates | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:116 | Log workouts | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:117 | Reminder done | kept: passes |
| JesseKit/Sources/JesseCore/PendingIntent.swift:118 | Reminder snoozed | kept: passes |
| JesseKit/Sources/JesseCore/AttachedContext.swift:45 | Context attached | kept: passes |
| JesseKit/Sources/JesseCore/JesseMode.swift:11 | Ask Jesse / Tell Jesse | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadSectioning.swift:40 | Today | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadSectioning.swift:42 | Yesterday | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadSectioning.swift:46 | MMMM yyyy | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadTitle.swift:111 | New conversation | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadFolders.swift:174 | \(count) \(noun) · \(range) | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadFolders.swift:197 | MMM d | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadFolders.swift:203 | \(string(lo, "MMM d"))–\(string(hi, "d")) | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadFolders.swift:207 | \(string(lo, "MMM d"))–\(string(hi, "MMM d")) | kept: passes |
| JesseKit/Sources/JesseConversations/ThreadFolders.swift:210 | \(string(lo, "MMM d yyyy"))–\(string(hi, "MMM d yyyy")) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:123 | Window | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:127 | Nutrient window | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:142 | Nothing has been measured yet, so there is nothing to roll up. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:158 | Last \(windowDays) days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:195 | Previous day | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:201 | Today | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:204 | Jump to today | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:215 | Next day | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:251 | Day type: \(DayStyleExplain.headline(dayStyle: today.dayStyle, isCarbLoad: gauges.isCarbLoad)). What this changes. | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:257 | Update the bridge to page back through earlier days. | kept: exempt |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:262 | showing \(today.date); nothing logged today yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:267 | couldn't refresh — showing the last update | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:394 | You're offline, so logging is paused. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:428 | \(DietSemantics.fmt(totals.cal)) cal · \(DietSemantics.fmt(totals.p))g protein | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:430 | \(DietSemantics.fmt(gauges.calories.value)) cal · \(gauges.protein.remaining) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:441 | Macros & calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:463 | Consistency | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:479 | Sources | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:495 | Patterns | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:503 | Food journal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:504 | \(today.meals.count) \(today.meals.count == 1 ? "meal" : "meals") · \(DietSemantics.fmt(DietSemantics.dayTotals(today.meals).cal)) cal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:511 | Exercise | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:512 | \(today.exercise.count) \(today.exercise.count == 1 ? "session" : "sessions") · \(DietSemantics.fmt(DietSemantics.burnedCalories(today.exercise))) cal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:519 | Weight | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:520 | Weight & trend | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:524 | the full history | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:533 | Progress | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:534 | Progress & pace | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:545 | Coach | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:546 | Coach's notes | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:561 | last \(sourcesRange) days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:562 | \(count) \(count == 1 ? "nutrient" : "nutrients") · last \(sourcesRange) days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:567 | \(DietSemantics.fmt(card.lbs)) lb / today / · last \($0) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:623 | \(DietSemantics.fmt(card.lbs)) lb | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:626 | \(DietSemantics.fmt(kg)) kg | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:631 | \(up ? "+" : "")\(String(format: "%.1f", delta)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:640 | \(DietSemantics.fmt(bf))% bf | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:642 | \(DietSemantics.fmt(lean)) lb lean | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:646 | last weigh-in \(last) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:665 | unavailable — \(subtitle) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:686 | Try again | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:692 | Not paired yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:693 | Can't reach the bridge | Can't reach Jesse |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:694 | Authentication failed | Pairing refused |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:695 | Bridge update needed | kept: exempt |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:696 | Today's data is unavailable | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:697 | Something went wrong | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:713 | Pair with your laptop bridge in Settings to see your diet dashboard. | Pair with Jesse in Settings to see your diet dashboard. |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:717 | Your token was rejected. Re-pair in Settings. | Jesse refused this device's pairing. Pair again in Settings. |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:719 | This bridge doesn't have the diet endpoint yet. Update the bridge on your laptop (0.5.0 or newer) and try again. | Update the bridge to 0.5.0 or newer to see the diet dashboard. |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:721 | The bridge is up but today's diet file couldn't be read. It usually regenerates on your next log. | Today's diet file couldn't be read. It is usually rebuilt on your next log. |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:723 | The reply couldn't be read. Try again in a moment. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:725 | The bridge returned an error (\(code)). Try again in a moment. | Jesse returned an error (\(code)). Try again in a moment. |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:750 | Meal / Log a meal:  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:751 | Snack / Log a snack:  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:752 | Weigh-in / Log a weigh-in:  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:753 | Workout / Log a workout:  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:766 | Finish the sentence… | kept: field |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:769 | This runs as a Tell turn on a new thread. Jesse logs it and the dashboard refreshes when it's done. | Starts a new conversation. The dashboard updates once Jesse has logged it. |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:782 | Quick log | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:786 | Cancel | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:790 | Send | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:834 | Loading today… | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:835 | Health | kept: passes |
| JesseKit/Sources/JesseDietDisplay/TodayScreen.swift:838 | Health | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:73 | at least | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:74 | at most | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:75 | within range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:172 | Calories: \(CaloriesHero.centerCaption(gauge)) | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:280 | Calories: \(NeutralMode.caloriesCenter(totals)) | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:305 | \(label): \(NeutralMode.macroCenter(grams)) | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:439 | Calorie sources: protein \(pct(split.proteinFraction)), carbs \(pct(split.netCarbsFraction)), fiber \(pct(split.fiberFraction)), fat \(pct(split.fatFraction)) | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:452 | \(Int((f * 100).rounded()))% | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:640 | \(prefix)\(v) / \(DietSemantics.fmt(t, decimals: gauge.decimals))\(gauge.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:651 | \(gauge.partial ? "≥" : "")\(Int((f * 100).rounded()))% | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:721 | carb-load day / ordinary day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:773 | carb-load day / ordinary day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:840 | View \(trend.nutrient.fullName) trend | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:864 | Done | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:884 | \(title) — \(valueLine) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:887 | What fed this: | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:893 | No logged food lists a measured \(breakdown.metric.label.lowercased()) value yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:896 | No logged food lists its \(breakdown.metric.label.lowercased()) yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:897 | No foods logged yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:914 | not estimated | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:915 | Not estimated (\(caption)): | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:918 | • \(u.name)\(amount) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:924 | On-device insight: | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:939 | \(c.name)\(amount):  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:940 | \(DietSemantics.fmt(c.value, decimals: metric.decimals)) \(metric.unit) — \(share)% | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:999 | Not estimated | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1019 | What fed this | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1064 | No logged food lists a measured \(breakdown.metric.label.lowercased()) value yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1067 | No logged food lists its \(breakdown.metric.label.lowercased()) yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1068 | No foods logged yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1087 | \(DietSemantics.fmt(contribution.value, decimals: metric.decimals)) \(metric.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1092 | \(Int((contribution.share * 100).rounded()))% | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1190 | On-device insight | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthComponents.swift:1247 | \(summary.headline) \(summary.nextAction) | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/HealthDisplay.swift:217 | \(label) unavailable | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:28 | All | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:181 | the last \($0) days / the full history | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:193 | Raise it with: \(nutrient.goodSourcesText). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:199 | Range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:258 | Where it comes from | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:259 | top foods over the last 7 or 30 days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:272 | Trend | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:280 | Top sources in this range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:289 | Gaps are days this nutrient wasn't measured — never counted as zero. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:291 |  Hollow points are partial days (a lower bound: at least this much). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:295 |  The dashed line is each day's own carb base; the shaded band above it is | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:296 |  optional exercise fuel, never an obligation. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:297 |  The dashed line is each day's own target, which moves with that day's | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:298 |  logged training — not one number across the range. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:301 |  Dimmed points are days that recorded no target of their own: | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:302 |  plotted, never judged. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:312 | No known \(nutrient.fullName) days in this range yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:388 | \(NutrientTrends.fmt(target, nutrient)) \(nutrient.unit) \(kindWord) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:436 | \(p.isPartial ? "≥" : "")\(NutrientTrends.fmt(p.value, nutrient)) \(nutrient.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:443 | \(NutrientTrends.deltaWords(d.delta(p.value), nutrient.unit)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:444 |  \(NutrientTrends.basisNoun(nutrient)) (\(NutrientTrends.fmt(d.value, nutrient))) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:447 | no target recorded that day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrendView.swift:453 | partial day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:33 | No nutrient has enough measured days to show a streak yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:52 | Streaks | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:59 | Consistency | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:86 | best \(streak.longest) \(streak.longest == 1 ? "day" : "days") · \(streak.lastMissLine) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:96 | \(streak.nutrient.fullName): current streak \(currentText),  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:97 | best \(streak.longest) days. \(streak.lastMissLine). \(streak.coverageNote) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaksView.swift:101 | no run / \(streak.current) \(streak.current == 1 ? "day" : "days") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:13 | \(v) / \(DietSemantics.fmt(t, decimals: g.decimals))\(g.unit) — \(g.remaining) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:15 | \(v)\(g.unit) — \(g.remaining) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:25 | Today is a carb-load day. The point is to top off glycogen before a long run or race, so the rules flip from an ordinary day. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:26 | Calories become a window, not a ceiling: 92–100% of target is the goal, so under-eating misses the point of a carb-load. Fat becomes a minimize-it ceiling — keep it low to leave calorie room for carbs. Protein and carbs stay floors (reach them or beat them). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:27 | Fiber is resting today: low-residue eating before a long effort is deliberate, so it shows a plain gray ring with no judgment. It returns to a 38g floor on your next normal day. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:31 | Today is an ordinary day, so the usual rules apply. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:32 | Calories are a ceiling — stay at or under target. Protein, carbs, and fiber are floors — reach them or beat them. Fat is a window: a 50g hormonal floor, a 65g working cap, a 70g hard cap. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:33 | On a carb-load day these flip — calories become a window, fat a minimize-it ceiling, and fiber rests — but not today. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:36 | Carb-load day / Today's day type | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:43 | On a carb-load day calories flip to a window: 92–100% of target is the goal. Under-eating a carb-load misses its point — it's there to top off glycogen before a long run or race. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:44 | That's why the gauge nudges you below 92%, not just above 100%: here the thing to watch is eating too little, not too much. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:45 | On a cut day calories are a ceiling — stay at or under target. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:46 | Today's target is a phase base plus half of your logged exercise calories added back, so a bigger training day earns a bit more food. Travel and maintenance days use a declared maintenance base instead, which simply arrives here as a larger target. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:47 | There's room to spare under target, a calm approach as you near it, and a gentle heads-up once you go over — never an alarm. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:66 | Protein is a floor — reach it or beat it. It preserves muscle while you cut at marathon-training volume. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:67 | Early in the day a low number just reads as coming along; still low late in the day, it earns a gentle nudge; at or past target, you're on track. There's no downside to going over. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:73 | Carbs are a floor — the remainder of your budget after protein and fat are set. Reach the base to fuel training. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:76 | The bonus row is extra carb budget you earned by exercising — optional fuel, not an obligation. Eat into it on a big day; skip it on an easy one. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:83 | On a carb-load day fat becomes a minimize-it ceiling: keep it low to leave calorie room for carbs. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:84 | Plenty of room well under the cap, a calm approach as you near it, and a gentle heads-up over. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:85 | Fat is a window, not just a cap. 50g is a hormonal floor — below it you risk low energy availability and fat-soluble vitamin uptake. 65g is the working ceiling; 70g the hard ceiling. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:86 | So the gauge gives a nudge BELOW 50g (that's too low — flagged on purpose), reads on track from 50–65g, and offers a heads-up above 65g — more firmly past the 70g hard cap. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:92 | Fiber rests on carb-load days. Low-residue eating before a long run or race is deliberate — an empty gut is the goal, so there's no judgment today. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:93 | It'll return to a 38g floor on your next normal day. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:94 | Fiber is a 38g floor for gut health and satiety. Reach it or beat it on a normal day. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:95 | It rests on carb-load days, when low-residue eating before a long effort is deliberate. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:126 |  — \(g.remaining) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:129 | \(prefix)\(v) / \(DietSemantics.fmt(t, decimals: g.decimals))\(g.unit)\(rem) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:138 | Sodium is a ceiling — stay at or under target. Most of a day's sodium hides in bread, cheese, cured meat, and restaurant food, not the salt shaker. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:140 | Saturated fat is a ceiling — stay at or under target. It's the butter, cheese, and fatty-meat share of your fat, kept in check for heart health while your total fat stays in its window. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:142 | Total sugars is shown for composition only — there's no red or green here. It counts natural sugars in fruit and dairy alongside any added, so a high number isn't automatically a problem. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:144 | Unsaturated fat is your total fat minus the saturated slice — the heart-healthy fats from olive oil, nuts, avocado, and fish. It's shown for composition only, with no target and no red or green. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:146 | Potassium is a floor — hit it or beat it. Fruit, potatoes, dairy, and beans carry most of it, and it's the mineral that balances sodium's effect on blood pressure. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:148 | Calcium is a floor — hit it or beat it. Dairy, fortified plant milks, tofu, and leafy greens carry most of it, and it builds bone and keeps muscles and nerves working. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:150 | Omega-3 is a floor — hit it or beat it. This counts the marine EPA and DHA in oily fish, shellfish, and roe, not the plant ALA in flax or walnuts. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:152 | Magnesium is a floor — hit it or beat it. Nuts, seeds, beans, whole grains, and leafy greens carry most of it, and it supports muscle, nerve, and sleep function. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:154 | Cholesterol here is shown for context only — there's no target and no red or green. What you eat moves your blood numbers far less than saturated fat, trans fat, and fiber do, and all three of those are already tracked with real goals. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:156 | Trans fat is a ceiling, and it counts two different fats at once: the industrial trans fat from partially hydrogenated oil, which has no safe amount, and the ruminant trans fat that occurs naturally in dairy and beef. Any day with yogurt, cheese, or butter carries a little of the natural kind, so a small number here is expected rather than a failure — the industrial share is what's worth avoiding. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:158 | Added sugar is a ceiling — stay at or under target. It counts only what was added, not the sugar that came with fruit or milk, which is exactly why it can carry a goal where total sugars can't. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:160 | Selenium is a range, not a floor: reach the low edge, stay under the high one. It's one of the few nutrients where more is genuinely worse — two Brazil nuts can cover a whole day, and a handful can overshoot it. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:162 | Vitamin D is a floor — hit it or beat it. This counts food only: oily fish, egg yolk, and fortified milk. Sun and supplements don't appear here, so a low number means low intake from food, not necessarily a low level in you. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:164 | Purines are shown for context only — no target, no red or green. They become uric acid, which matters if gout does and mostly doesn't otherwise; for most people the body makes far more than the diet supplies. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:166 | Mercury is judged over a rolling 7-day window, never on a single day — that's the timescale your body clears it on. One tuna steak is not a problem; one every day is what the weekly number is watching for. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:168 | Caffeine is a ceiling: stay at or under target. The note beside the number says how much of it came late in the day, because for sleep the timing matters more than the daily total. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:170 | Iodine is a range, not a floor: reach the low edge, stay under the high one. Both edges are real, because too much iodine disturbs the thyroid as surely as too little does. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:172 | Iron is shown for context only: no target, and no red or green. What you eat says very little about your iron status, which only a blood test can establish. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:174 | Retinol is a ceiling, and it counts preformed vitamin A from animal foods alone. The beta carotene in carrots and greens is not counted, because the body converts only as much of it as it needs. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:176 | Oxalate is shown for context only: no target, and no red or green. It matters mainly for people who form kidney stones, and the numbers are estimates from published tables. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:178 | Omega-6 is shown for composition only: no target, and no red or green. No ratio against omega-3 is drawn here, because the omega-3 figure counts marine EPA and DHA alone. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:185 | This is the total across the last \(window.days) days\(span), not today's. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:191 | in this window | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:193 | No food logged \(scope) lists a \(n.displayName.lowercased()) value yet, so there's nothing to total — every item is under \"Not estimated\" below. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:195 | Some logged foods don't list their \(n.displayName.lowercased()), so this total is a floor — the real number is at least this much. Those items are listed under \"Not estimated\" below, never counted as zero. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:202 | Part of the day isn't estimated, so being under the low edge here proves nothing — the foods that weren't measured could carry it well past. The row says what IS known: at least this much so far. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:205 | No target is set for it, so it's shown as a plain value with no goal to judge against. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:212 | \(DietSemantics.fmt(net.net)) net · \(DietSemantics.fmt(net.burned)) burned | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:214 | Net is what you ate minus what exercise burned. The striped portion of the bar shows what your training bought back. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:215 | It's a rough accounting — the calorie target already adds part of your exercise back — so read it as context, not a second budget. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:221 | Both paces are 14-day regressions of your weigh-ins. The trough pace regresses the rolling daily minima — a smoothed read that's the primary signal. The raw pace regresses every point, so it's noisy and swings with water weight. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:222 | The zone chip judges the pace against this phase's target band. A wide split between trough and raw usually means hydration noise, not real change — trust the trough. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:233 | These are 28-day regressions over a composition window: one of fat mass, one of lean mass. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:234 | Losing fat fast is good — but only while lean change stays small. Lean loss under 0.5 lb/week is good, 0.5–1.0 is worth watching, and over 1.0 is a concern (you're burning muscle, not just fat). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:241 | These are morning weigh-ins. Day-to-day jumps of 1–4 lb are mostly water and glycogen, not fat gained or lost. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:242 | That's exactly why the trend line and the trough regression exist — they see through the daily noise to the real direction. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:247 | trough vs raw | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:248 | \(DietSemantics.fmt($0)) lb/wk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:249 | trough \(t) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:253 | fat vs lean | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:254 | \(DietSemantics.fmt($0)) lb/wk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:255 | \(DietSemantics.fmt($0)) lb/wk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Explainers.swift:256 | fat \(f) · lean \(l) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthRings.swift:30 | \(DietSemantics.fmt(gauge.value, decimals: gauge.decimals))\(gauge.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthRings.swift:37 | \(gauge.label): \(centerLabel(gauge)), \(gauge.remaining) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthRings.swift:38 | . \(note) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthRings.swift:39 | . \(DietSemantics.blowoutCaption) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthRings.swift:66 | \(grouped(net.intake, locale: locale)) eaten · \(grouped(net.burned, locale: locale)) burned · \(grouped(net.net, locale: locale)) net | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthRings.swift:95 | Normal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:163 | Calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:164 | Protein | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:165 | Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:166 | Carbs | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:167 | Fiber | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:168 | Sodium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:169 | Saturated Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:170 | Total Sugars | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:171 | Potassium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:172 | Calcium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:173 | Omega-3 (EPA+DHA) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:174 | Magnesium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:175 | Unsaturated Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:176 | Cholesterol | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:177 | Trans Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:178 | Added Sugar | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:179 | Purines | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:180 | Mercury | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:181 | Selenium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:182 | Vitamin D | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:183 | Caffeine | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:184 | Iodine | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:185 | Iron | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:186 | Retinol | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:187 | Oxalate | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:459 | Falling short in a deficit costs lean mass and slows recovery. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:460 | Low fiber hurts digestion, satiety, and cholesterol. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:461 | Chronically high sodium raises blood pressure and urinary calcium loss, though a heavy-sweat runner needs some. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:462 | Sustained high saturated fat raises LDL and cardiovascular risk. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:463 | Fruit and dairy sugar is fine; added sugar drives energy swings. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:464 | Low potassium worsens blood pressure, cramps, and recovery. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:465 | Low calcium risks bone loss, which matters under high-impact running at 51. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:466 | Low marine omega-3 means less anti-inflammatory and cardiovascular support. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:467 | Low magnesium worsens cramps, sleep, and energy metabolism. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:468 | Too far under stalls recovery and performance; too far over stalls the cut. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:469 | Too low hurts hormones and satiety; keep most of it unsaturated. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:470 | Carbs are the endurance runner's fuel; too low tanks long runs. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:471 | The good-fat share of total fat; a higher share is better. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:472 | Dietary cholesterol moves blood cholesterol far less than saturated and trans fat do. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:473 | Trans fat raises LDL and lowers HDL at once; there is no safe amount. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:474 | Added sugar crowds out nutrition and drives energy swings in a deficit. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:475 | High purine intake feeds uric acid, which matters only if gout does. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:476 | Methylmercury accumulates over weeks; a steady high intake is the risk, not one meal. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:477 | Too little impairs thyroid and antioxidant function; too much is genuinely toxic. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:478 | Low vitamin D means poor calcium absorption, which matters under high-impact running at 51. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:479 | Caffeine's daily limit is 400 mg; for sleep, when it was drunk matters more than the total. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:480 | Too little iodine and too much both disturb the thyroid, which is why it is a range. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:481 | Iron intake says nothing about iron status; only a ferritin test does. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:482 | Preformed vitamin A accumulates; only liver or cod liver oil approaches the 3,000 µg limit. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:483 | Oxalate matters for kidney-stone formers, more so when dehydrated. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:484 | Omega-6 is shown for composition only; no ratio against marine omega-3 is drawn. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:494 | whole grains | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:495 | cured meats / packaged food | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:496 | fatty meat / coconut and palm oil | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:497 | sweetened drinks | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:498 | leafy greens | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:499 | leafy greens / fortified foods | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:500 | oily fish (salmon, sardines, mackerel, anchovy) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:501 | pumpkin seeds / dark chocolate / leafy greens / whole grains | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:502 | balance to the day's plan | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:503 | olive oil | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:505 | olive oil / oily fish | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:506 | organ meat / dairy fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:507 | partially hydrogenated oil / some fried food / some baked goods | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:508 | sweetened drinks / breakfast cereal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:509 | organ meat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:510 | king mackerel / bigeye tuna | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:511 | Brazil nuts / whole grains | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:512 | oily fish / egg yolk / fortified milk / UV-grown mushrooms | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:513 | energy drinks / dark chocolate | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:514 | sea fish / iodized salt | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:515 | red meat / fortified cereals / leafy greens | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:516 | cod liver oil / egg yolk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:518 | sunflower oil / corn oil / soybean oil / poultry skin | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:600 | not enough data | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:967 | at or above floor | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:968 | under ceiling | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:969 | in range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:971 | near floor | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:972 | near ceiling | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:973 | near cap | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:975 | under floor | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:976 | over ceiling | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:977 | out of range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1148 | total fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1149 | \(name) \(fmt(b.value, b.nutrient)) \(b.nutrient.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1151 | \(amount) (\(String(format: "%.1f", m))x the \(fmt(t, b.nutrient)) \(b.nutrient.unit) target) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1154 | \(amount) (over the \(fmt(cap, b.nutrient)) \(b.nutrient.unit) cap) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1158 | TODAY RAN HOT (one day, not a pattern — the medians below smooth it away):  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1205 | level with | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1206 | \(fmt(abs(r))) \(unit) \(r > 0 ? "over" : "under") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1220 | No day in this range recorded its own target, so nothing here is judged. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1228 | that day's own carb base / that day's own target | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1250 | the last \($0) logged days / all \(t.daysInWindow) logged days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1253 | \(name): no known days in \(t.windowDays == nil ? "the series" : "this range") yet. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1256 | \(name): known on \(t.daysKnown) of \(window). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1257 | Median \(fmt(median, t.nutrient)) \(t.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1264 |  \(rawMedian) (range \(fmt(lo, t.nutrient))–\(fmt(hi, t.nutrient)) \(t.unit)). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1266 |  \(rawMedian). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1272 |  Median \(deltaWords(md, t.unit)) \(basisNoun(t.nutrient)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1273 |  (raw median \(fmt(median, t.nutrient)) \(t.unit)). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1275 |  Under the base on \(t.countUnderTarget) of \(t.daysJudged) judged days. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1276 |  Over on \(t.countOverTarget) of \(t.daysJudged) judged days, | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1277 |  under on \(t.countUnderTarget). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1279 |  \(rawMedian). \(noArchivedTargets) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1284 |  \(rawMedian). \(noArchivedTargets) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1288 |  \(rawMedian) vs a \(fmt(one, t.nutrient)) \(t.unit) \(word). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1290 |  \(rawMedian), against each day's own \(word). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1293 |  Under the floor on \(t.countUnderTarget) of \(t.daysJudged) judged days. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1294 |  Over the ceiling on \(t.countOverTarget) of \(t.daysJudged) judged days. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1300 |  \(t.daysTargetUnknown) of those days recorded no target of their own | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1301 |  and are in no count here. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1306 |  Not enough logged days yet to call a trend. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1308 |  Trend: \(t.direction.label). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1315 |  Coverage is thin here, so read this as a hint, not a pattern. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1317 |  This is a consistent gap, not a one-off. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1319 |  This is a standing pattern, not a one-off. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1385 | \(nutrient.fullName) (\(kindLabel(nutrient.kind)) \(nutrient.unit)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1388 | Carbs (floor, that day's own base) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1389 | \(nutrient.fullName) (delta vs that day's own target) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1392 | \(nutrient.fullName) (\(kindLabel(nutrient.kind)) \(fmt(one, nutrient)) \(nutrient.unit)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1394 | \(nutrient.fullName) (\(kindLabel(nutrient.kind)), that day's own, \(nutrient.unit)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1396 | \(nutrient.fullName) (\(kindLabel(nutrient.kind)) \(nutrient.unit)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1403 | \(w) insufficient data | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1410 | \(w) raw median \(fmt(median, t.nutrient)) known \(t.daysKnown)/\(t.daysInWindow), | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1411 |  no day recorded its own target | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1413 | \(w) median \(signedDelta(md)) \(t.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1415 | , under on \(t.countUnderTarget) of \(t.daysJudged) judged days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1416 | , over on \(t.countOverTarget) of \(t.daysJudged) judged days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1420 | , known \(t.daysKnown)/\(t.daysInWindow) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1421 | , targets known \(t.daysJudged)/\(t.daysKnown) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1424 | \(w) median \(fmt(median, t.nutrient)) known \(t.daysKnown)/\(t.daysInWindow) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1427 |  under \(t.countUnderTarget)/\(t.daysJudged) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1429 |  over \(t.countOverTarget)/\(t.daysJudged) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1431 |  no targets recorded | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1437 | , targets known \(t.daysJudged)/\(t.daysKnown) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1441 | \(prefix): \(segments.joined(separator: "; ")). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1459 | \(nutrient.fullName) (band \(fmt(band.floor, nutrient)) to  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1460 | \(fmt(band.ceiling, nutrient)) \(nutrient.unit)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1464 | \(w) insufficient data | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1468 | \(w) median \(fmt(median, t.nutrient)) known \(t.daysKnown)/\(t.daysInWindow) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1469 |  under \(under)/\(t.daysKnown) over \(over)/\(t.daysKnown) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1471 | \(prefix): \(segments.joined(separator: "; ")). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1504 | the user | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1528 | NUTRIENT WINDOWS (known days only — a gap is never a low day).  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1529 | Use these to tell a persistent pattern from a single day: call out what is  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1530 | consistently on-track and what is a standing problem across 7/30/all. For each  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1531 | standing problem below, EVERY day: say what the level is doing to \(ownerName)  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1532 | (the consequence), where they are getting or missing it (the real top sources),  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1533 | and one or two concrete fixes from their good-source foods — favoring what is in  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1534 | season and already in their kitchen, and fitting the calorie deficit. Never  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1535 | present a coverage gap as a low day.  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1536 | Calorie and carb targets are PER-DAY and exercise-adjusted (calories rise with  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1537 | that day's training; carbs above the base are optional fuel), so raw intake  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1538 | says nothing about a deficit on its own — frame calories as NET: intake minus  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1539 | that day's logged exercise. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1557 | \(n.fullName): standing \(verb) — \(n.whyItMatters) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1559 |  Top sources (logged): \(sources.joined(separator: ", ")). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1560 |  \(primary[n]!.kind == .floor ? "Raise it with" : "Cut it from"): \(n.goodSourcesText). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientTrends.swift:1578 | (Rollup truncated to fit — lower-priority nutrients omitted, informational first.) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:58 | No logged food in the last \(windowDays) days carries a measured  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:59 | nutrient value yet, so there is nothing to rank. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:76 | Last \(windowDays) days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:81 | Sources | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:121 | Range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:125 | Source range | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:141 | \(ranking.contributorCount) \(ranking.contributorCount == 1 ? "food" : "foods") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:152 | \(ranking.nutrient.fullName):  | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:153 | no measured sources | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:193 | Nothing logged in the last \(windowDays) days carries a measured  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:194 | \(nutrient.fullName.lowercased()) value, so there is nothing to rank. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:212 | Top sources | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:230 | \(nutrient.fullName) trend | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:231 | how much, day by day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:237 | the last \(windowDays == 7 ? 7 : 30) days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:242 | \(nutrient.fullName) sources | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:251 | Measured total | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:255 | \(r.isPartial ? "≥" : "")\(NutrientTrends.fmt(r.knownTotal, nutrient)) \(nutrient.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:273 | \(NutrientTrends.fmt(entry.value, nutrient)) \(nutrient.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:283 | on \(entry.days) \(entry.days == 1 ? "day" : "days") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:287 | \(entry.name): \(NutrientTrends.fmt(entry.value, nutrient)) \(nutrient.unit),  | kept: accessibility |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:288 | \(NutrientSources.pct(entry.share)) of the measured total,  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSourcesView.swift:289 | on \(entry.days) \(entry.days == 1 ? "day" : "days") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:33 | Day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:96 | no known days in the last \(daysInWindow) logged days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:97 | no logged days in this window | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:99 | known \(daysKnown) of \(daysInWindow) logged days | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:100 |  · \(partialCount) partial | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:101 | not enough data — \(known) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:201 | range \(NutrientTrends.fmt(lo, read.nutrient))–\(NutrientTrends.fmt(hi, read.nutrient))  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:202 | \(read.nutrient.unit) · \(read.coverage) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:226 | Each row is the median of the days this nutrient was actually measured.  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:227 | A day it wasn't measured is a gap, never a zero, so it neither lowers the median  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientWindows.swift:228 | nor counts against the goal. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/FoodContributions.swift:35 | Calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/FoodContributions.swift:203 | Some logged foods are missing this detail, so the list above may not add up to the total. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/FoodContributions.swift:292 | The food detail behind this covers fewer days than the total does, so the list above may not add up to it. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:399 | there — nice | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:400 | \(fmt(target - value, decimals: decimals))\(unit) to go | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:409 | room for \(fmt(target - value, decimals: decimals))\(unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:410 | right on target | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:411 | \(fmt(value - target, decimals: decimals))\(unit) over | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:417 | \(fmt(fatFloor - grams))g to the 50g floor | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:418 | in range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:419 | \(fmt(grams - fatCap))g above the range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:433 | \(fmt(value - ceiling, decimals: decimals))\(unit) above the range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:436 | in the \(fmt(floor, decimals: decimals))–\(fmt(ceiling, decimals: decimals))\(unit) range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:438 | at least \(fmt(value, decimals: decimals))\(unit) so far | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:439 | \(fmt(floor - value, decimals: decimals))\(unit) to the  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:440 | \(fmt(floor, decimals: decimals))\(unit) floor | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:449 | \(fmt(low - value)) more to go | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:450 | in window | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:451 | \(fmt(value - target)) over | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:460 | some protein would help before the day's out | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:466 | a little fat would help — you're under the 50g floor | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:489 | Calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:497 | Calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:572 | resting today (carb-load) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:671 | reference \(fmt(target!, decimals: decimals))\(unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:744 | not tracked yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:755 | above \(fmt(line, decimals: n.displayDecimals))\(unit) for the day —  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:756 | worth a glance, not a limit | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:788 | \(fmt(late, decimals: n.displayDecimals))\(n.unit) after \(clock) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:790 |  · \(untimed) item\(untimed == 1 ? "" : "s") with no time not counted | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:842 | \(total.days)-day total | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:857 | \(n.displayName) (\(days)-day) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:864 | \(total.days)-day total, \($0) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:865 | \(total.days)-day total | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:867 | \(span) — not today's number. \(total.unknownItemCount)  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:868 | \(total.unknownItemCount == 1 ? "food is" : "foods are") not estimated,  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:869 | so this is a floor. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:870 | \(span) — not today's number. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:877 | These are running totals over the last several days, not today's numbers — some  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:878 | limits are defined over a week rather than a day. A food that wasn't measured is  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:879 | a gap, never a zero, so a total with gaps is a floor. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:906 | color: \(caption) median of \(days) logged \(days == 1 ? "day" : "days") · number: today | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:908 | only \(days) logged \(days == 1 ? "day" : "days") — not enough for a \(caption) read, so this is today's | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:914 | today ran hot — well past the day's line | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:920 | \(unknownItemCount) item\(unknownItemCount == 1 ? "" : "s") not estimated | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1023 | \(n) \(unit) past \(t.title) / \(n) \(unit) to \(t.title) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1171 | Sodium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1172 | Saturated Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1173 | Trans Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1174 | Unsaturated Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1175 | Cholesterol | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1176 | Total Sugars | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1177 | Added Sugar | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1178 | Potassium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1179 | Calcium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1180 | Omega-3 (EPA+DHA) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1181 | Magnesium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1182 | Selenium | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1183 | Vitamin D | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1184 | Purines | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1185 | Mercury | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1186 | Caffeine | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1187 | Iodine | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1188 | Iron | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1189 | Retinol | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1190 | Oxalate | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1441 | Sodium is the part of salt that pushes blood pressure up when it stays high over time — about 400 mg of it in every gram of salt. Stay under most days. A long or hot run sweats sodium out, so those days can run higher on purpose. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1443 | Saturated fat is just one slice of your total fat — a sub-budget with its own cap, not a limit on fat overall. The rest of your fat is fine: olive oil, fish, nuts, and egg yolks are unsaturated and can run high. Only this saturated slice has a ceiling to stay under. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1445 | Potassium is the counterweight to sodium and helps pull blood pressure down. It's a floor to reach, not a limit. Labels often leave it out, so a low or \"not tracked yet\" reading usually means it couldn't be measured, not that you ate none — bananas, potatoes, beans, and salmon are loaded with it. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1447 | This is every sugar in your food — the natural sugar in fruit, milk, and yogurt plus any added, all summed. Labels can't split the two, so there's no target here and no red or green. It's healthy from fruit and dairy; use the food list below to see whether it's those or added sugar worth trimming. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1449 | This is the rest of your fat once the saturated slice is set aside — the olive oil, nuts, avocado, and fish fats that are good for your heart. It's shown for composition only: no target, no red or green. A high number here just means most of your fat is the healthy kind. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1451 | Calcium is a floor to reach, not a limit — it builds bone and keeps muscles and nerves firing. Dairy, fortified plant milks, tofu, and leafy greens carry most of it. Labels often leave it out, so a low or \"not tracked yet\" reading usually means it couldn't be measured, not that you ate none. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1453 | Omega-3 here is the marine EPA and DHA in oily fish, shellfish, and roe — the heart- and brain-supporting fats, counted as a floor to reach. It does NOT include the plant ALA in flax, walnuts, or chia. Most foods leave it off the label, so a low or \"not tracked yet\" reading usually means it couldn't be measured. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1455 | Magnesium is a floor to reach, not a limit — it supports muscle and nerve function, blood sugar, and sleep. Nuts, seeds, beans, whole grains, and leafy greens are loaded with it. Labels often leave it out, so a low or \"not tracked yet\" reading usually means it couldn't be measured, not that you ate none. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1457 | Food contains no HDL and no LDL — those are the carriers your blood makes, not something on a plate, so no meal is \"good\" or \"bad\" cholesterol. Dietary cholesterol moves blood cholesterol far less than we once thought, which is why there's no target here and no red or green. The levers that do move your LDL are the three already tracked: saturated fat, trans fat, and fiber. This number comes from a solid database lookup, so it's a good estimate, and it's here for context only. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1459 | Trans fat comes in two kinds. The industrial kind, from partially hydrogenated oil in fried food and some baked goods, has no safe amount — it raises LDL and lowers HDL at once, the only fat that does both. The ruminant kind occurs naturally in milk fat and beef, at a few percent of that fat, and doesn't carry the same risk at the doses a normal diet delivers. The number here is both together: label-derived and near-exact where a label declares it, estimated where it's the natural dairy share. So a small reading on a yogurt or cheese day is expected rather than a failure — no industrial trans fat is the goal worth acting on, and the ceiling covers your total. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1461 | This is the added share ONLY — the sugar put in, not the sugar that came with the fruit or the milk. That's what makes it judgeable where total sugars isn't: 40g is a real ceiling, and there's no natural-sugar confusion hiding inside it. It's label-derived and near-exact, so what you see is close to what you ate. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1463 | Selenium is a range, not a floor: 55µg is the amount to reach, and 300µg is a real upper limit — one of the few nutrients where more is genuinely worse, not just wasted. Two Brazil nuts can clear the whole day. Read the number loosely: selenium in food tracks the selenium in the soil it grew in, and that varies by an order of magnitude between regions, so a database figure is the right ballpark and not a measurement of what you actually ate. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1465 | Vitamin D is a floor to reach — it's what lets you absorb the calcium you eat, and it matters more under high-impact running. Oily fish, egg yolk, and fortified milk carry most of the dietary share; sun does the rest, and none of that sun shows up here. The food number is a solid database lookup, so a low reading means low intake FROM FOOD, which is not the same as a low blood level. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1467 | Purines break down into uric acid, which is what gout is about. There's no target and no red or green here: the response is individual, and for most people the diet share is a fraction of what the body makes on its own. Above roughly 500mg in a day the number is worth a glance, nothing more. Treat it as a rough species average — organ meat, anchovies, sardines, and some shellfish are high, but the spread WITHIN any one food is wide, so read the order of magnitude, never the exact figure. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1469 | Mercury is judged over a rolling 7-day window, never on one day, because that's the timescale your body clears it on — one tuna steak isn't a problem, one every day is. The reference is 105µg a week. Treat the number as a rough species average: mercury varies enormously between individual fish of the same species, by size and by where it was caught, so this is the order of magnitude and never a precise figure. Big predators (swordfish, king mackerel, bigeye tuna) carry the most; salmon, sardines, and shrimp carry very little. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1471 | Caffeine's limit for healthy adults is 400 mg a day, about five espressos. For sleep, timing matters more than the total: caffeine's half-life is roughly five hours, so this row also shows how much came after 14:00. Values are typical amounts per drink, not measurements. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1473 | Iodine is a range: 150 µg is the daily need and 600 µg is the adult upper limit, because too much disturbs the thyroid as surely as too little. Sea fish, dairy, eggs and iodized salt supply it; salmon, trout and most plants carry very little. Dairy iodine changes with the season, so read the number as approximate. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1475 | Iron is shown without a target. Men have no regular way to lose iron, so stores tend to climb with age and red meat, while distance running loses a little through sweat and foot strike. Intake doesn't tell you your status; a ferritin blood test does. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1477 | This counts preformed vitamin A (retinol) from animal foods only, against the 3,000 µg adult upper limit. The vitamin A in carrots and greens is beta carotene, which the body converts only as needed, so it isn't counted. In practice only liver or cod liver oil gets near the limit. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1479 | Oxalate is shown for information only. It matters for people who form kidney stones, more so when dehydrated. Spinach, chard, rhubarb and almonds carry the most. Values are estimates from published tables. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1481 | Omega-6 is mostly linoleic acid, from seed oils, nuts and poultry. It's shown for information only. There's no omega-6 to omega-3 ratio here, because the omega-3 figure counts only marine EPA and DHA, and a ratio against that would mislead. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1510 | Protein | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1511 | Carbs | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1512 | Fiber | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1513 | Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1633 | \(macro.displayName) \(DietSemantics.fmt(t.grams(for: macro)))\(u) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DietSemantics.swift:1728 | exercise fuel (optional) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:61 | No targets recorded for this day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:66 | \(CaloriesHero.grouped(totals.cal, locale: locale)) eaten | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:73 | \(CaloriesHero.grouped(net.burned, locale: locale)) burned · \(CaloriesHero.grouped(net.net, locale: locale)) net | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:108 | Archived day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:109 | Rebuilt from logs | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:110 | Updated \($0) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthHistory.swift:113 | Updated \($0) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:80 | not measured on any of the \(daysLogged) logged days yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:81 | nothing logged yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:83 | over \(daysJudged) measured \(daysJudged == 1 ? "day" : "days") of \(daysLogged) logged | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:84 |  — thin coverage, read it as a hint | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:91 | no measured days yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:92 | no miss in the \(daysJudged) measured \(daysJudged == 1 ? "day" : "days") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:97 | missed on the most recent logged day (\(lastMissDate)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:100 | \(days) \(days == 1 ? "day" : "days") since the last miss (\(lastMissDate) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:101 | , \(known) measured \(known == 1 ? "day" : "days") since) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:112 | A day a nutrient wasn't measured doesn't break a streak, but it doesn't extend one  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:113 | either. Every count below is over the days that were actually measured. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:237 | no active streak — \(streaks.count) \(streaks.count == 1 ? "nutrient" : "nutrients") tracked | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientStreaks.swift:239 | \(best.nutrient.fullName) \(best.current) \(best.current == 1 ? "day" : "days") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:29 | Findings | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:30 | Ruled out | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:31 | Watching | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:39 | The interval excludes zero, it survives the check for asking many  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:40 | questions at once, and both halves of the history agree. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:42 | Measured, and the whole interval sits inside the smallest difference  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:43 | that would matter. A null measured this well is a result. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:45 | Not settled either way yet. Each row says how many days it has and  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:46 | roughly how many more it needs. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:52 | 1 finding / \(c.findings) findings | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:53 | \(finding), \(c.ruledOut) ruled out, \(c.watching) watching | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:74 | not enough days yet | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:77 | \(short) · \(others) more | kept: passes |
| JesseKit/Sources/JesseDietDisplay/Patterns.swift:102 | \(s) \(q.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:30 | Carb-load day — let's get fuelling. / Nothing logged yet today. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:31 | Log a meal and the day starts to take shape. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:48 | You're a bit under the fuel window — lean on carbs to top off the tank. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:51 | You're well over on calories — worth easing back the rest of the evening. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:52 | A little over on calories — easy to ease back tomorrow. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:54 | A bit high on fat — ease back to leave calorie room for carbs. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:58 | Nothing needed yet — eat when you're hungry; there's plenty of room to fuel training. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:60 | To round out the day: \(actionPhrase(names)) this evening. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:63 | Well fuelled — carry on. / Nicely balanced — carry on. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:70 | Worth a quick look. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:72 | Carb-load day — keep the fuel coming. / Solid day. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:74 | Carb-load day — nicely fuelled. / You're on track today. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:76 | Carb-load day — just getting going. / Good start — the day's just getting going. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:124 | a little more | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:125 | a little more \(names[0]) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/DaySummary.swift:126 | some \(names[0]) and some \(names[1]) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:88 | Macros & calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:116 | Net calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:151 | Calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:166 | Net calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:167 | Eaten | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:168 | Burned | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:169 | Net | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:196 | \(DietSemantics.fmt(totals.grams(for: m)))g | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:204 | \(prefix)\(DietSemantics.fmt(gauge.value, decimals: gauge.decimals))\(n.unit) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:254 | Over the last week | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:290 | Micronutrients | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:301 | \(DietSemantics.fmt(bonus.consumed)) / \(DietSemantics.fmt(bonus.pool))g | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:329 | \(DietSemantics.fmt(net.net)) net | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:332 | \(DietSemantics.fmt(net.intake)) in · \(DietSemantics.fmt(net.burned)) burned | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:377 | Food journal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:391 | cal today | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:413 | \(DietSemantics.fmt(DietSemantics.subtotal(of: meal).cal)) cal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:438 | \(DietSemantics.fmt(cal)) cal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:453 | Subtotal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:455 | \(DietSemantics.fmt(t.cal)) cal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:478 | ~\(DietSemantics.fmt(tot.cal)) cal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:492 | Source: \(source) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:500 | Planned | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:533 | No exercise logged | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:543 | Exercise | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:579 | Duration | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:581 | Distance / \(DietSemantics.fmt(dist))\(ex.unit.map { " \($0)" } ?? "") | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:583 | Pace | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:584 | Avg HR | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:585 | Calories | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:623 | Toward targets | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:630 | Fat vs lean | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:632 | Fat | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:636 | Lean | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:653 | Body composition (today) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:659 | Progress & pace | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:671 | Goals | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:673 | Start / \(DietSemantics.fmt($0)) lb | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:675 | \(DietSemantics.fmt(t.weight)) lb | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:697 | needs \(DietSemantics.fmt1(pace)) lb/wk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:720 | \(DietSemantics.fmt($0)) lb/wk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:733 | \(Int((frac * 100).rounded()))% | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:765 | \(DietSemantics.fmt(leanLbs)) lb lean (\(DietSemantics.fmt(100 - bfPct))%) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:769 | \(DietSemantics.fmt(fatLbs)) lb fat (\(DietSemantics.fmt(bfPct))%) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:797 | Notes | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:804 | What's ahead | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:819 | — \(CoachHTML.plainText(author)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDetailViews.swift:828 | Coach's notes | kept: passes |
| JesseKit/Sources/JesseDietDisplay/HealthDashboardModel.swift:97 | You're offline, so logging is paused. Nothing was sent and nothing is waiting to send — try again once the bridge is reachable. | You're offline, so logging is paused. Nothing was sent and nothing is waiting to send; try again once Jesse can be reached. |
| JesseKit/Sources/JesseDietDisplay/HealthDashboardModel.swift:102 | Saved offline, will apply when the bridge is back. | Saved offline. Sends when Jesse is back. |
| JesseKit/Sources/JesseDietDisplay/HealthDashboardModel.swift:108 | This device hasn't loaded your dashboard yet, so there's nothing to show. It'll be here the next time the bridge is reachable. | This device hasn't loaded your dashboard yet. It appears once Jesse can be reached. |
| JesseKit/Sources/JesseDietDisplay/HealthDashboardModel.swift:118 | Showing the last dashboard loaded | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:96 | Unnamed item | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:102 | Only foods with a measured value for this nutrient are ranked. A food the log  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:103 | never measured is unknown, not zero, so it is left out of both the list and the  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:104 | total the shares are taken against. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:233 |  and  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:235 | mostly \(names) — \(pct(share)) of the measured total | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:236 | , from a single day | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:243 | Known on \(r.daysKnown) of \(r.daysInRange) logged  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:244 | \(r.daysInRange == 1 ? "day" : "days") in this range. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:246 |  \(r.unmeasuredItems) logged \(r.unmeasuredItems == 1 ? "food" : "foods")  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:247 | in the range carry no measured value, so the total is at least this much. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:250 |  \(r.hiddenContributors) smaller  | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:251 | \(r.hiddenContributors == 1 ? "contributor is" : "contributors are") not listed. | kept: passes |
| JesseKit/Sources/JesseDietDisplay/NutrientSources.swift:258 | \(Int((min(max(fraction, 0), 1) * 100).rounded()))% | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:16 | All | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:103 | the last \($0) days / the full history | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:109 | Range | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:123 | Body fat % | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:130 | Weight & trend | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:162 | \(t.shortLabel) \(DietSemantics.fmt(t.weight)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:191 | \(DietSemantics.fmt(p.lbs)) lb | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:192 | \(DietSemantics.fmt(bf))% bf | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:215 | Pace | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:217 | Trough | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:221 | Raw | kept: passes |
| JesseKit/Sources/JesseDietDisplay/WeightTrendView.swift:235 | \(DietSemantics.fmt($0)) lb/wk | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:29 | Energy audit | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:40 | \(Patterns.heading(section.verdict)) (\(section.rows.count)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:47 | Patterns | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:61 | Withheld: \(withheld). | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:67 | Maintenance about \(kcal(m)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:70 | \(kcal(lo, unit: false)) to \(kcal(hi)) | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:92 | \(n) kcal | kept: passes |
| JesseKit/Sources/JesseDietDisplay/PatternsView.swift:117 | \(result.title). \(result.sentence) | kept: accessibility |
| JesseKit/Sources/JesseSearch/SearchExpansionCaption.swift:23 | Also searching: \(SearchQueryRules.caption(model.result.concepts)) | kept: passes |
| JesseKit/Sources/JesseSearch/SearchExpansionCaption.swift:30 | Expanding search… | kept: passes |
| JesseKit/Sources/JesseSearch/SearchExpansionCaption.swift:46 | Off. Search matches only the words you type. | kept: passes |
| JesseKit/Sources/JesseSearch/SearchExpansionCaption.swift:49 | Not running: \(reason) Search matches only the words you type. | kept: passes |
| JesseKit/Sources/JesseSearch/SearchFieldDriving.swift:20 | Search conversations | kept: passes |
| JesseKit/Sources/JesseSpeech/SpeechAnalyzerFileTranscriber.swift:93 | speech transcription isn’t available on this device | kept: passes |
| JesseKit/Sources/JesseSpeech/SpeechAnalyzerFileTranscriber.swift:172 | the download stopped making progress | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:178 | the paired bridge doesn’t transcribe recordings yet | the bridge needs an update to transcribe recordings |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:180 | the bridge’s transcription is switched off | Jesse's transcription is switched off |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:182 | the bridge didn’t accept this device’s token | Jesse didn't accept this device's token |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:184 | the recording is larger than the Studio accepts | the recording is larger than Jesse accepts |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:186 | the bridge answered \(status) | Jesse answered \(status) |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:225 | \(label), sent from the Studio to \(host ?? "a hosted service") | \(label), sent to \(host ?? "a hosted service") |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:257 | The Studio’s default | Jesse's default |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:258 | The Studio’s default (\(names[0])) | Jesse's default (\(names[0])) |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:259 | The Studio’s default (\(names[0]), then \(names[1]) if that fails) | Jesse's default (\(names[0]), then \(names[1]) if that fails) |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:421 | this device isn’t paired with a Jesse bridge | this device isn't paired with Jesse |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:465 | the bridge’s answer couldn’t be read | Jesse's answer couldn't be read |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:471 | this device is no longer paired | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:488 | the bridge’s answer couldn’t be read | Jesse's answer couldn't be read |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:491 | the Studio no longer has this recording’s run — it restarted, or the result expired | Jesse no longer has this recording; it restarted, or the result expired |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:493 | the bridge answered \(other) | Jesse answered \(other) |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:601 | the Studio | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:614 | it doesn’t read .\(url.pathExtension) files | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:713 | contact with it was lost mid-transcription | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:752 | The Studio wasn’t used (\(why)), so this was transcribed on \(place) — expect more mistakes in names, numbers and dates. | Jesse couldn't transcribe this (\(why)), so \(place) did. Expect more mistakes in names, numbers and dates. |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:772 | \(studioName) · \($0) | \(progressName) · \($0) |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:803 | \(e.label), hosted at \(host) | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:809 | a hosted engine at \(host) (\(primary.label)), not the Studio | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:810 | \(base), checked against \($0) | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:812 | \(studioName) (\(primary.label), checked against \(second)) | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:813 | \(studioName) (\(primary.label)) | kept: passes |
| JesseKit/Sources/JesseSpeech/StudioTranscription.swift:818 | the run ended without saying why | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:48 | Language spoken in “\(model.sourceName)” | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:50 | Transcribed on the Studio by your Jesse bridge, or on this device when the Studio can’t be reached. The recording goes to the bridge, never to the cloud assistant, and it is deleted in both places as soon as the text exists. | Jesse transcribes it, or this device does when Jesse can't be reached. The audio never goes to the assistant that answers you, and is deleted once transcribed. |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:56 | Transcribe Recording | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:62 | Cancel | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:65 | Transcribe | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:97 | Preparing “\(sourceName)”… | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:99 | Sending “\(sourceName)” to the Studio… \(percent)% | Sending “\(sourceName)” to Jesse… \(percent)% |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:101 | Waiting for the Studio to finish another recording… | Waiting for Jesse to finish another recording… |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:103 | Downloading the speech model… \(percent)% | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:105 | Cleaning up the audio… | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:107 | Transcribing “\(sourceName)”… \(percent)% | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:109 | Cross-checking with a second engine… \(percent)% | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:111 | Comparing the two readings… | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:127 | on \(engine) | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:133 | Cancel | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:138 | \(label), on \($0) | kept: accessibility |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:162 | Dismiss | kept: accessibility |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:188 | Transcribe with | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:190 | A hosted engine receives the recording from the Studio to transcribe it, and nothing else does. The transcript says which engine read it. | A hosted engine gets a copy of the recording to transcribe it. |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:227 | Try again with… | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:232 | Try “\(offer.sourceName)” again with another engine | kept: accessibility |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:234 | Try again | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:235 | Try transcribing “\(offer.sourceName)” again | kept: accessibility |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:237 | Discard | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachmentViews.swift:238 | Discard “\(offer.sourceName)” | kept: accessibility |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:125 | this Mac | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:127 | this device | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:175 | Speech Recognition is off — turn it on in Settings › Privacy & Security › Speech Recognition, then attach “\(sourceName)” again. | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:177 | This device can’t transcribe \(language). Choose a different language and try again. | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:179 | Couldn’t install the \(language) speech model: \(Self.terminated(reason)) | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:181 | Couldn’t read “\(sourceName)” — it isn’t audio this device can open. | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:183 | No speech was recognized in “\(sourceName)”. Check the language is right and that there is audible speech in it. | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:185 | Transcribing “\(sourceName)” stopped making progress, so it was given up on. Try again. | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:187 | Couldn’t transcribe “\(sourceName)”: \(Self.terminated(reason)) | kept: passes |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:189 | The Studio wouldn’t take “\(sourceName)”: \(Self.terminated(reason)) | Jesse wouldn't take “\(sourceName)”: \(Self.terminated(reason)) |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:191 | Transcribing “\(sourceName)” on the Studio failed: \(Self.terminated(reason)) | Jesse couldn't transcribe “\(sourceName)”: \(Self.terminated(reason)) |
| JesseKit/Sources/JesseSpeech/AudioFileTranscribing.swift:193 | Transcribing “\(sourceName)” was cancelled. | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachment.swift:294 | the shared container isn’t available | kept: passes |
| JesseKit/Sources/JesseSpeech/RecordingAttachment.swift:335 | this device has no speech transcription available | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:93 | no model | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:94 | not a lookup | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:95 | no hits | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:96 | timed out | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:98 | failed: \(why) | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:116 | answered (\(value.citations.count) cited) | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:175 | no model | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:243 | prompt too large even halved | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:273 | Today is \(clock.todaySentence).\n | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:276 | The asker is \(asker).\n | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:280 | \n\nNOTE \(chunk.reference)\n\(chunk.text) | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnswerer.swift:415 | (\p{Nd}+(?:[.,]\p{Nd}+)*)(?: ?(\p{L}+))? | kept: passes |
| JesseKit/Sources/JesseVault/OfflineAnswerService.swift:151 | %@ — %@ · %d hits · %d chunks · %d chars · %.1f s · %@ | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteWriter.swift:105 | Today.md is written by the bridge, not by this app. | Today.md is written by Jesse, not by this app. |
| JesseKit/Sources/JesseVault/VaultNoteWriter.swift:122 | It couldn't be queued for the Studio, so it wasn't written: \(error.localizedDescription) | It couldn't be saved to send to Jesse, so it wasn't written: \(error.localizedDescription) |
| JesseKit/Sources/JesseVault/VaultNoteWriter.swift:202 | Today.md is written by the bridge, not by this app. | Today.md is written by Jesse, not by this app. |
| JesseKit/Sources/JesseVault/VaultNoteWriter.swift:211 | It couldn't be queued for the Studio: \(error.localizedDescription) | It couldn't be saved to send to Jesse: \(error.localizedDescription) |
| JesseKit/Sources/JesseVault/FoundationModelProbeSession.swift:30 | unavailable — this device is not eligible | kept: passes |
| JesseKit/Sources/JesseVault/FoundationModelProbeSession.swift:31 | unavailable — Apple Intelligence is off | kept: passes |
| JesseKit/Sources/JesseVault/FoundationModelProbeSession.swift:32 | unavailable — the model is still downloading | kept: passes |
| JesseKit/Sources/JesseVault/FoundationModelProbeSession.swift:33 | unavailable — unknown reason | kept: passes |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:14 | 1 change from this device hasn't reached the Studio yet. | 1 change on this device isn't sent yet. |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:15 | \(count) changes from this device haven't reached the Studio yet. | \(count) changes on this device aren't sent yet. |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:19 | Your \(entry.record.kind.noun) of \(VaultWikiLink.basename(entry.record.path)) conflicts with the Studio's copy. | Your \(entry.record.kind.noun) of \(VaultWikiLink.basename(entry.record.path)) conflicts with Jesse's copy. |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:22 | Keep mine | kept: passes |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:23 | Take the Studio's | Take Jesse's |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:88 | Compare the two versions | kept: passes |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:90 | This device | kept: passes |
| JesseKit/Sources/JesseVault/VaultWriteNotices.swift:91 | The Studio | Jesse's copy |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:384 | \(VaultStrandRecord.slug(of: held)) is not in the vault any more, so every strand is showing. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:405 |  and  | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:406 |  and  | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:409 | \(names) \(verb) not in the vault any more, so every note is showing. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:410 | \(names) \(verb) not in the vault any more, so the filter dropped \(gone.count == 1 ? "it" : "them"). | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:592 | Vault | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:596 | Search every note | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:780 | in \($0) / across strands | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:782 | 1 line / \(count) lines | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:783 | \(lines) in \(section.label) \(place) | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:785 | Latest \(section.label) \(place) | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:791 | No line under \(section.label) has all of those words. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:792 | No dated line under \(section.label) yet. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:832 | Archived | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:856 | Strand | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:860 | Pick one strand | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:867 | Section: \(section.label) | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:902 | Strand: \(strandTitle(path)). Change | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:909 | Show every strand | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:936 | Strand | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:937 | Filter strands | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:940 | Done | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:958 | All strands | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:973 | All strands, \(count) notes | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1001 | \(note.title), archived | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1036 | \(line.date.map { "\($0), " } ?? "")\(line.text), \(line.title) | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1050 | 1 note / \(count) notes | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1064 | Recently changed in \(folder) | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1065 | Recently updated / Recently changed | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1073 | No note in this copy of the vault has all of those words. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1075 | No note under \(folder) has all of those words. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1080 | Nothing under \(folder) yet. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1086 | Every note in \(folder) is archived. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1095 | \(selection.count) folders | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1101 | All folders | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1102 | \(first.name) +\(selection.count - 1) | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1108 | \(showing ? "Hide" : "Show") archived \(strands ? "strands" : "notes") | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1113 | Scope | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1120 | Search scope | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1145 | Pick folders | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1146 | Folders: \(model.folders.paths.joined(separator: ", ")). Change | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1158 | Clear | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1162 | Show every folder | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1180 | (and subfolders) | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1191 | Folder: \(entry.path)\(entry.includesSubfolders ? ", and subfolders" : ""). Change | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1193 | This folder only / Include subfolders | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1206 | Remove \(entry.path) | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1207 | Remove \(entry.path) | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1216 | This folder only / Include subfolders | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1222 | Remove | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1229 | No vault folder yet | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1231 | Point Jesse at the Obsidian copy of your vault in Settings, and every note becomes searchable on this device — with or without the bridge. | Pick the Obsidian copy of your vault in Settings to search every note on this device, even when Jesse can't be reached. |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1249 | Indexing the vault… | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1260 | Nothing is indexed yet. | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1263 | Index the vault now | kept: passes |
| JesseKit/Sources/JesseVault/VaultBrowserView.swift:1330 | \(hit.title), line \(hit.line) | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:80 | Cancel | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:86 | Save | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:104 | This note changed on disk while you were editing. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:106 | Reload | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:112 | Overwrite | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:113 | Keep editing | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:115 | Reload takes the version on disk and discards what you typed. Overwrite keeps what you typed and replaces what is there now. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:117 | Overwrite the newer version? | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:119 | Overwrite | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:126 | Cancel | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:128 | Whatever was written to this note since you opened it will be gone. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:130 | Discard your changes? | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:131 | Discard | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:136 | Keep editing | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:138 | Restore unsaved edit? | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:139 | Restore | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:145 | Discard | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:148 | This note was left with changes that were never saved. \(entry.age). | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:353 | Cancel | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorView.swift:356 | Apply | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationReview.swift:38 | Review my annotations in  | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationReview.swift:55 | Sent | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationReview.swift:56 | Queued for the morning routine | Saved for the morning routine |
| JesseKit/Sources/JesseVault/OfflineWriteLog.swift:38 | not found in file | kept: passes |
| JesseKit/Sources/JesseVault/OfflineWriteLog.swift:153 | \(file) · \(kind.display) · \(before)\(bytes) B · \(String(checksum.prefix(8))) | kept: passes |
| JesseKit/Sources/JesseVault/OfflineWriteLog.swift:155 | \(file) · \(bytes) B · \(status.display) · \(summary) | kept: passes |
| JesseKit/Sources/JesseVault/VaultWriteOutbox.swift:204 | HTTP \(status): \(String(decoding: body.prefix(200), as: UTF8.self)) | kept: passes |
| JesseKit/Sources/JesseVault/VaultWriteOutbox.swift:207 | The bridge's answer was not a list. | Jesse's answer couldn't be read. |
| JesseKit/Sources/JesseVault/VaultIndex.swift:60 | This system's SQLite was built without FTS5, so the vault cannot be indexed. | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:61 | The index could not be opened: \(why) | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:62 | \(what) failed: \(why) | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:150 | \(added) new, \(updated) changed, \(removed) gone, \(unchanged) unchanged | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:151 | , \(failed) unreadable | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:152 |  (stopped early) | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:153 |  in %.2f s | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:214 | code \(rc) | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:297 | WHERE \($0.clause)  | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:298 | SELECT path, title, mtime, size FROM files \(clause)ORDER BY mtime DESC LIMIT ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:330 | SELECT count(*) FROM files; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:331 | SELECT count(*) FROM chunks; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:332 | SELECT count(*) FROM links; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:350 | SELECT path, title, mtime, size FROM files WHERE path = ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:366 | SELECT path FROM files ORDER BY path; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:390 | SELECT id FROM chunks WHERE path = ? ORDER BY id; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:412 | SELECT body FROM chunks WHERE path = ? AND line_start = ? LIMIT 1; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:427 | SELECT target FROM links WHERE from_path = ? ORDER BY rowid; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:488 |  AND \($0.clause)\n | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:540 |  WHERE \($0.clause) | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:683 | PRAGMA user_version = \(Self.schemaVersion); | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:749 | PRAGMA journal_mode = WAL; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:750 | PRAGMA synchronous = NORMAL; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:751 | PRAGMA busy_timeout = 5000; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:752 | PRAGMA foreign_keys = OFF; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:756 | PRAGMA user_version; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:763 | PRAGMA user_version = \(Self.schemaVersion); | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:778 | DELETE FROM chunks WHERE path = ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:781 | DELETE FROM links WHERE from_path = ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:790 | INSERT INTO links(from_path, target) VALUES (?, ?); | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:824 | DELETE FROM chunks WHERE path = ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:827 | DELETE FROM links WHERE from_path = ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:830 | DELETE FROM files WHERE path = ?; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:843 | SELECT path, mtime, size FROM files; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:853 | BEGIN IMMEDIATE; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:877 | code \(rc) | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:926 | SELECT 1 FROM files WHERE path = ? LIMIT 1; | kept: passes |
| JesseKit/Sources/JesseVault/VaultIndex.swift:938 | SELECT path FROM files WHERE \(column) = ? LIMIT 3; | kept: passes |
| JesseKit/Sources/JesseVault/VaultWikiLink.swift:147 | \(names) is not in this copy of the vault. | kept: passes |
| JesseKit/Sources/JesseVault/VaultWikiLink.swift:148 | Not in this copy of the vault: \(names). | kept: passes |
| JesseKit/Sources/JesseVault/VaultStrandRecord.swift:35 | All | kept: passes |
| JesseKit/Sources/JesseVault/VaultStrandRecord.swift:36 | Decisions | kept: passes |
| JesseKit/Sources/JesseVault/VaultStrandRecord.swift:37 | Done | kept: passes |
| JesseKit/Sources/JesseVault/VaultStrandRecord.swift:38 | Status | kept: passes |
| JesseKit/Sources/JesseVault/VaultStrandRecord.swift:39 | Drafts | kept: passes |
| JesseKit/Sources/JesseVault/VaultStrandRecord.swift:40 | Later | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorModel.swift:147 | Tick items on the Today tab; this file is rewritten by the bridge. | (removed) |
| JesseKit/Sources/JesseVault/VaultNoteEditorModel.swift:151 | Too long to edit here. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteEditorModel.swift:195 | This note was never read, so there is nothing to write over. | kept: passes |
| JesseKit/Sources/JesseVault/OwnerNameSettingsRows.swift:21 | Owner name | kept: passes |
| JesseKit/Sources/JesseVault/OwnerNameSettingsRows.swift:22 | (the owner's own name, withheld here) | First name, other names, surname |
| JesseKit/Sources/JesseVault/OwnerNameSettingsRows.swift:23 | How your notes name you. Separate several forms with commas,  | kept: passes |
| JesseKit/Sources/JesseVault/OwnerNameSettingsRows.swift:24 | the one you go by first. On-device answers use it for questions about \"me\" and  | kept: passes |
| JesseKit/Sources/JesseVault/VaultScope.swift:26 | All | kept: passes |
| JesseKit/Sources/JesseVault/VaultScope.swift:27 | Strands | kept: passes |
| JesseKit/Sources/JesseVault/VaultSearch.swift:36 |  AND  | kept: passes |
| JesseKit/Sources/JesseVault/VaultSearch.swift:59 |  OR  | kept: passes |
| JesseKit/Sources/JesseVault/VaultSearch.swift:154 | Also searched:  | kept: passes |
| JesseKit/Sources/JesseVault/FoundationVaultAnswerSession.swift:27 | The answer in at most 60 words, taken only from the notes given. Empty when abstaining. | kept: passes |
| JesseKit/Sources/JesseVault/FoundationVaultAnswerSession.swift:29 | The exact note paths the answer came from, copied from the NOTE headers | kept: passes |
| JesseKit/Sources/JesseVault/FoundationVaultAnswerSession.swift:32 | true when the notes given do not contain the answer | kept: passes |
| JesseKit/Sources/JesseVault/FoundationVaultAnswerSession.swift:90 | vault answer failed: \(error.localizedDescription, privacy: .public) | kept: passes |
| JesseKit/Sources/JesseVault/FoundationVaultAnswerSession.swift:155 | generation failed | kept: passes |
| JesseKit/Sources/JesseVault/VaultEditStash.swift:43 | Unsaved since \(stashed.formatted(date: .abbreviated, time: .shortened)) | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteTicker.swift:39 | This note changed while it was open; reload and try again. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteTicker.swift:40 | This note changed while it was open; reload and try again. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:81 | HTTP \(status) | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:87 | The bridge's note was not the contract. | Jesse's copy of the note couldn't be read. |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:278 | The Obsidian copy on this device is behind. Showing the Studio's copy | The Obsidian copy on this device is behind. Showing Jesse's copy |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:280 | , saved \(modified.formatted(date: .abbreviated, time: .shortened)). | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:283 | Offline: the Studio couldn't be reached, so this is the copy on this device. | Offline: Jesse can't be reached, so this is the copy on this device. |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:285 | This note doesn't exist on the Studio. Showing the copy on this device only. | Jesse doesn't have this note. Showing the copy on this device only. |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:288 | \(VaultWikiLink.basename(name)) doesn't exist on the Studio, and there's no copy on this device. | Jesse doesn't have \(VaultWikiLink.basename(name)), and there's no copy on this device. |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:295 |  Your change is shown on it and hasn't reached the Studio yet. |  Your change is shown on it and isn't sent yet. |
| JesseKit/Sources/JesseVault/VaultNoteOpener.swift:298 | Only the first 64 KB are shown, and it can't be edited here. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:77 | No folder matches \u{201C}\(trimmedFilter)\u{201D}. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:88 | This folder | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:100 | Folders | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:104 | Filter folders | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:110 | Cancel | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:114 | Done | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:128 | Clear | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:131 | Clear the selection | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:175 | This folder, \(folder.name), \(counts) | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:176 | \(name), \(counts) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:180 | This folder only / Include subfolders | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:197 | Open \(folder.path) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:198 | Open \(folder.name) | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:206 | This folder only / Include subfolders | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:214 | Deselect | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:230 | , \(plural(folder.noteCount, "note")) with subfolders | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:236 | No folder selected / \(count) selected | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderPicker.swift:240 | 1 \(noun) / \(count) \(noun)s | kept: passes |
| JesseKit/Sources/JesseVault/LookupGate.swift:105 | it asks for a draft | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:106 | it asks for something to be written | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:107 | it asks for a summary | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:108 | it asks for a summary | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:109 | it asks for a plan | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:110 | it asks for a comparison | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:111 | it asks for an email | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:112 | it asks for a message | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:113 | it asks for a rewrite | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:114 | it asks for a translation | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:115 | it asks to log something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:116 | it asks to schedule something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:117 | it asks for a reminder | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:122 | it asks to track something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:123 | it asks to add something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:124 | it asks to record something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:125 | it asks for a note | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:126 | it asks to save something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:127 | it asks to remember something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:128 | it asks to set something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:129 | it asks to book something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:130 | it asks to buy something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:131 | it asks to cancel something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:132 | it asks to delete something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:133 | it asks to remove something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:134 | it asks to send something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:135 | it asks to move something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:136 | it asks to update something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:137 | it asks to create something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:275 | it is empty | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:276 | no words | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:277 | it has no words to look up | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:278 | too long | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:279 | it is longer than a lookup | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:281 | not a question | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:282 | it is not a question | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:285 | addressed request | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:286 | it asks the assistant to do something | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:289 | live state | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:290 | it asks how things are right now, which notes cannot know | kept: diagnostic |
| JesseKit/Sources/JesseVault/LookupGate.swift:293 | request verb: \(verb.verb) | kept: diagnostic |
| JesseKit/Sources/JesseVault/InboxCaptureService.swift:56 | No vault folder is held on this device — pick it in Settings. | kept: passes |
| JesseKit/Sources/JesseVault/InboxCaptureService.swift:58 | Couldn't write to the vault: \(why) | kept: passes |
| JesseKit/Sources/JesseVault/InboxCaptureService.swift:184 | It couldn't be queued for the Studio, so it wasn't written: \(error.localizedDescription) | It couldn't be saved to send to Jesse, so it wasn't written: \(error.localizedDescription) |
| JesseKit/Sources/JesseVault/InboxCaptureService.swift:311 | Goes straight into the vault's Inbox on this device, and syncs when this device next can. | kept: passes |
| JesseKit/Sources/JesseVault/InboxCaptureService.swift:313 | Filed against \(path) in the vault's Inbox on this device. | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:51 | Phone | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:52 | Mac | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:64 | Nothing to capture. | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:66 | That is \(characters) characters; a capture holds \(limit).  | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:67 | Shorten it, or send it to Jesse when the Studio is back. | Shorten it, or send it to Jesse once Jesse is back. |
| JesseKit/Sources/JesseVault/InboxCapture.swift:107 | Inbox | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:181 | \(directory)/\(isoDay(now, timeZone: timeZone))-\(platform.suffix).md | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:188 | # \(platform.heading) captures \(isoDay(now, timeZone: timeZone)) | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:217 | - \(clock(now, timeZone: timeZone)) (\(label(device: device))):  | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:219 | `\(path)`  | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:264 | unknown device | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:317 | # \(described.platform.heading) captures \(described.day)\n\n | kept: passes |
| JesseKit/Sources/JesseVault/InboxCapture.swift:342 | [captured offline · \(path)] | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:70 | [on-device · offline] | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:105 | No owner name is set (Settings › Vault folder › Owner name), so \"my\" and \"I\"  | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:106 | could not be matched to your notes. | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:121 | - [\($0.reference)](\(link($0))) | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:125 | \n\nNot found in the vault on this device. | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:133 | \n\nNot tried on the device: \(because). | kept: passes |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:142 |  Queued for the bridge. |  Sends to Jesse when it's back. |
| JesseKit/Sources/JesseVault/OfflineLookupRouting.swift:196 | \(path)#\(line ?? 0) | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:89 | Highlight | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:90 | Replace | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:91 | Delete | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:92 | Insert | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:93 | Comment | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:134 | Add a comment, or leave it empty | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:135 | What it should say instead | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:136 | The words to add | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:137 | What you want to say | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:145 | Highlight | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:146 | Replace the selection | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:147 | Insert words | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:148 | Leave a comment | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:149 | Delete the selection | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:215 | Select within one line to annotate. | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:216 | Select the words to mark first. | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:217 | That selection is no longer in this note. | kept: passes |
| JesseKit/Sources/JesseVault/VaultAnnotationMarkup.swift:295 | 1 annotation / \(count) annotations | kept: passes |
| JesseKit/Sources/JesseVault/StrandMenu.swift:108 | Open note | kept: passes |
| JesseKit/Sources/JesseVault/StrandMenu.swift:109 | Discuss this strand | kept: passes |
| JesseKit/Sources/JesseVault/StrandMenu.swift:110 | Search this strand | kept: passes |
| JesseKit/Sources/JesseVault/StrandMenu.swift:111 | Decisions | kept: passes |
| JesseKit/Sources/JesseVault/StrandMenu.swift:112 | Copy link | kept: passes |
| JesseKit/Sources/JesseVault/ExpansionConcepts.swift:155 | \($0.word): \($0.alternatives.joined(separator: ", ")) | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:239 | NEAR(\(phrase(form)) \(phrase(word))*, \(Self.subjectWindow)) | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:242 | {heading title} : ( / OR  | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:284 | this morning | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:285 | this afternoon | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:286 | this evening | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:287 | this week | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:288 | next week | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:306 | d MMM / MMM d / d MMMM / MMMM d | kept: passes |
| JesseKit/Sources/JesseVault/LookupPlan.swift:307 | EEE d MMM / EEE MMM d / EEE d MMMM / EEE MMMM d | kept: passes |
| JesseKit/Sources/JesseVault/VaultCheckboxEdit.swift:161 | Tick items on the Today tab; this file is rewritten by the bridge. | Tick items on the Today tab; Jesse rewrites this file. |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:41 | (\(column) LIKE '\(segment)/%' OR \(column) LIKE '%/\(segment)/%') | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:66 | NOT \(VaultArchive.sql(column)) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:174 | (\(column) LIKE ? ESCAPE '\\' AND substr(\(column), 1, length(?)) = ? | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:177 |  AND \(column) NOT LIKE ? ESCAPE '\\' | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:182 |  OR  | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:217 | \(column) LIKE ? ESCAPE '\\' | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolderSelection.swift:226 |  AND  | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:34 | No path given. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:35 | “\(p)” is an absolute path; only paths inside the vault are allowed. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:36 | “\(p)” leads outside the vault folder. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:37 | “\(p)” is inside a dot directory, which is never read or written. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:38 | “\(p)” is not UTF-8 text. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:39 | Could not read “\(p)”: \(why) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:40 | Could not write “\(p)”: \(why) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:41 | “\(p)” changed on disk since it was read; nothing was written. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:42 | “\(p)” is not in this copy of the vault. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:88 | the coordinated read never ran | kept: passes |
| JesseKit/Sources/JesseVault/VaultFile.swift:120 | the coordinated read never ran | kept: passes |
| JesseKit/Sources/JesseVault/OfflineAnswerCarry.swift:54 | Answered offline on this device | kept: passes |
| JesseKit/Sources/JesseVault/OfflineAnswerCarry.swift:109 | Q: \(pair.question.trimmingCharacters(in: .whitespacesAndNewlines))\n | kept: passes |
| JesseKit/Sources/JesseVault/OfflineAnswerCarry.swift:110 | A: \(pair.answer.trimmingCharacters(in: .whitespacesAndNewlines)) | kept: passes |
| JesseKit/Sources/JesseVault/OfflineAnswerCarry.swift:112 | \nfrom: \(pair.paths.joined(separator: ", ")) | kept: passes |
| JesseKit/Sources/JesseVault/VaultWikiRoute.swift:108 | [\(escaped(label(for: String(inner))))](\(VaultWikiRoute(target: target).url.absoluteString)) | kept: passes |
| JesseKit/Sources/JesseVault/VaultRenderBenchmark.swift:42 | Note: \(path) | kept: passes |
| JesseKit/Sources/JesseVault/VaultRenderBenchmark.swift:43 | Size: \(bytes) bytes, \(lines) lines, \(blocks) blocks | kept: passes |
| JesseKit/Sources/JesseVault/VaultRenderBenchmark.swift:44 | Parse: %.2f ms (median of %d) | kept: passes |
| JesseKit/Sources/JesseVault/VaultRenderBenchmark.swift:45 | Render: %.2f ms (median of %d) | kept: passes |
| JesseKit/Sources/JesseVault/VaultReaderChrome.swift:87 | Raw / Formatted | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:587 | Capture about this note | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:604 | Edit | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:607 | Edit this note | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:682 | Can't open that note | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:698 | Reveal in Finder | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:700 | Show in Files | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:874 | Send to Jesse | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:900 | Local copy on this device | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:901 | Local copy — modified \(modified.formatted(date: .abbreviated, time: .shortened)) | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:917 | Note properties | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:945 | Edit here | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:989 | This note is long; only the first \(VaultNoteDocument.byteLimit / 1024) KB is shown. | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:1110 | Done / Not done | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:1125 | Done / Not done | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:1126 | Double tap to \(checked ? "untick" : "tick") this item | kept: accessibility |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:1264 | Show all \(rows.count) rows | kept: passes |
| JesseKit/Sources/JesseVault/VaultNoteReaderView.swift:1351 | Done | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:58 | Not set | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:59 | Ready — \(url.lastPathComponent) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:60 | Stale — pick the folder again | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:61 | Pick the folder again — \(reason) | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:89 | No vault folder has been picked on this device. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:90 | The saved folder bookmark is stale — pick the folder again. | kept: passes |
| JesseKit/Sources/JesseVault/VaultFolder.swift:91 | The folder could not be opened: \(reason) | kept: passes |
| JesseKit/Sources/JesseVault/VaultRetriever.swift:145 | Prompt size not measured — using \(budget.chunkCount) note extracts,  | kept: passes |
| JesseKit/Sources/JesseVault/VaultRetriever.swift:146 | \(budget.totalCharacters) characters. | kept: passes |
| JesseKit/Sources/JesseVault/VaultRetriever.swift:148 | Measured prompt size \(measured) characters — using \(budget.chunkCount)  | kept: passes |
| JesseKit/Sources/JesseVault/VaultRetriever.swift:149 | note extracts, \(budget.totalCharacters) characters. | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:57 | Availability: \(availability) | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:59 | Largest prompt accepted: \(largestPromptCharacters) characters | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:61 | Largest prompt accepted: not measured | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:64 | 2,000-character round trip: %.2f s | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:66 | 2,000-character round trip: not measured | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:101 | Model unavailable — nothing was measured and nothing was sent anywhere. | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:120 | Every prompt up to the \(Self.ceiling)-character ceiling was accepted; the real limit is higher. | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:134 | Even a \(Self.startCharacters)-character prompt was refused. | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:144 | The timed round trip failed: \(error.localizedDescription) | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:176 | Reply with the single word OK. Ignore the notes that follow.\n\n | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:183 | Summarise the notes below in about twenty words.\n\n | kept: passes |
| JesseKit/Sources/JesseVault/ModelProbe.swift:190 | The kiln was rebuilt in the spring and the first firing went better than anyone expected.  | kept: passes |
| JesseKit/Sources/JesseVault/VaultCaptureSheet.swift:42 | What do you want to remember? | kept: field |
| JesseKit/Sources/JesseVault/VaultCaptureSheet.swift:62 | Capture | kept: passes |
| JesseKit/Sources/JesseVault/VaultCaptureSheet.swift:68 | Capture to Inbox | kept: passes |
| JesseKit/Sources/JesseVault/VaultCaptureSheet.swift:71 | Cancel | kept: passes |
| JesseKit/Sources/JesseVault/VaultCaptureSheet.swift:75 | Save | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsModel.swift:130 | Showing the last board loaded, fetched just now. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsModel.swift:132 | Showing the last board loaded, fetched \(span) ago. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:65 | Showing the note as it was last read. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:94 | This item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:111 | From \(path) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:124 | This note is long; only the first part is shown. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:141 | This item is gone | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:142 | It's no longer in today's day file — the morning rebuild dropped it, or its wording changed. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:145 | Can't reach the bridge | Can't reach Jesse |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:158 | This note is long; only the first part is shown. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:180 | Offline copy, read from this device | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:181 | Offline copy from this device — the note as it was  | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:188 | What it is / Where it came from / Due / Priority | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:189 | Done so far / Done means / Who knows more | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:195 | Summary paused: the bridge is not reachable. | Summary paused: Jesse can't be reached. |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:225 | Writing the summary… | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:230 | Writing the summary | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:249 | The summary couldn't be written: \($0) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:250 | The summary couldn't be written. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:286 | Looks done | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:287 | Looks no longer needed | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:288 | Overdue | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:291 | \(word). \(relevance.reason) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:312 | \(citation.channel.label) · \(citation.account) · \(citation.date) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:317 | \(citation.channel.label), \(citation.account), \(citation.date) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:335 | Sent messages were not searched. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:339 | Not searched:  | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:347 | \(person.name) — \(person.role). \(person.knows) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:360 | Also worth knowing | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:379 | Close as stale | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:382 | Ticks this item off, recording why | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:399 | Source note, \(note.path) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:403 | No note behind this item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailView.swift:442 | The note is empty. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:521 | Added \(added) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:522 | updated \(updated) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:576 | Move up | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:577 | Move down | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:578 | Move to top | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:579 | Move to Do Now | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySemantics.swift:596 | Move to section | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:54 | Completed / Not completed | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:55 | \(state), saved offline and waiting to send | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:111 | Open \(link.chipLabel) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:329 | Double-click to open | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:403 | Open item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:429 | Queued | Not sent yet |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:435 | Saved offline, waiting to send | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:442 | Postponed | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:448 | Postponed until tomorrow | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:458 | Overdue / Maybe done | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:465 | Overdue. \(relevance.reason) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:466 | May already be done. \(relevance.reason) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:504 | Postponed until tomorrow. \(String(attributed.characters)) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:536 | Open this item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:560 | Open | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:599 | Bring back to today / Postpone until tomorrow | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:607 | Discuss this item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:615 | Close it at source | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayItemRow.swift:675 | Actions for \(item.lead) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:173 | Project: Tag1 | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:177 | Personal | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:178 | Project: Personal | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:182 | Network | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:183 | Project: Network | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:187 | Via Con Me | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:188 | Project: Via Con Me | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:192 | Perseido | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:193 | Project: Perseido | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:201 | No project | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayProjectPalette.swift:202 | No project | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:45 | File order | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:46 | By project | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:47 | Oldest first | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:63 | The day as the file has it. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:64 | Grouped by project, on screen only — the file is unchanged. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:65 | Longest-waiting first, on screen only — the file is unchanged. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:103 | Focus — move to Do Now | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:104 | Focus — top of this section | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:114 | Do Now | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodaySort.swift:115 | Top | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:79 | Pending (\(intents.count)) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:84 | Pending changes, \(intents.count), some refused | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:85 | Pending changes, \(intents.count) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:130 | Retry | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:132 | Tell Jesse | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:135 | Discard | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:172 | Waiting | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:173 | Sending | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:174 | Sent | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayPendingSection.swift:175 | Not applied | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDashboardModel.swift:350 | Showing the last day loaded | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDashboardModel.swift:544 | You're offline, so the day is read-only. Nothing was saved and nothing is waiting to send — try again once the bridge is reachable. | You're offline, so the day is read-only. Nothing was saved and nothing is waiting to send; try again once Jesse can be reached. |
| JesseKit/Sources/JesseTodayDisplay/TodayDashboardModel.swift:549 | Saved offline, will apply when the bridge is back. | Saved offline. Sends when Jesse is back. |
| JesseKit/Sources/JesseTodayDisplay/TodayDashboardModel.swift:921 | That item isn't in today's day file any more — a rebuild dropped it, or its wording changed. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDashboardModel.swift:930 | The day file changed while that was being saved, so it wasn't applied. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDashboardModel.swift:932 | \(lead) Your note, to use again: \(note) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:159 | Work | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:206 | Runs | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:208 | Runs | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:209 | Every run across all projects | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:229 | View | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:238 | Show | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:250 | No day file yet | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:251 | Today.md is written by the morning routine. Once it has run, the day shows up here. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:254 | Can't reach the bridge | Can't reach Jesse |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:262 | You're offline | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:263 | This device hasn't loaded a day file yet, so there's nothing to show. It'll be here the next time the bridge is reachable. | This device hasn't loaded a day file yet. It appears once Jesse can be reached. |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:354 | 1 item closed itself since the last Process updates. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:355 | \(autoClosed) items closed themselves since the last Process updates. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:381 | Open Today.md from this device | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:385 | Opens the local copy of the day file as a note | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:389 | Today | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:514 | Discuss | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:521 | Close at source | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:530 | Bring back / Not today | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:622 | this item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:648 | Order | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:662 | Order every section: \(selection.label) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:675 | Needs action (\(count)) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:679 | Needs action, 1 item / Needs action, \(count) items | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:690 | Showing 1 item that needs action | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:691 | Showing \(count) items that need action | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:693 | \(live), plus 1 you just handled | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:694 | \(live), plus \(held) you just handled | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:697 | Show the full day | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:698 | Shows only the items the Today badge counts. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:699 | Nothing left that needs action | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:701 | Every Do Now item and standing item is done or set aside for today. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:731 | Filter on / Filter off | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:823 | Processing updates | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:834 | Process 1 checked item | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:835 | Process \(count) checked items | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:852 | Nothing is checked off yet, so there's nothing to close at source. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:879 | Standing item | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:892 | Will be closed at source | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:897 | Each item's project file and Dashboard entry are updated, then the lines leave Today.md. If that leaves the day short, it's topped up from the Dashboard. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:902 | You're offline, so this can't run yet. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:909 | Process updates | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:912 | Cancel | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:915 | Process | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:942 | Today's note | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:965 | Today's note | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:966 | Collapse / Expand | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:998 | \(open) open, \(postponed) postponed | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:1011 | \(open) open, \(postponed) postponed | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:1012 | \(open) open | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:1036 | Order \(section.name): \(sort.label) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:1099 | Dismiss | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:1129 | Showing the last day loaded. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayListView.swift:1140 | Your change is saved and will land when the current turn finishes. | Saved. It applies once Jesse finishes what it's doing. |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:108 | \(title) isn't in this copy of the vault, and the bridge couldn't be reached for it. | \(title) isn't in this copy of the vault, and Jesse couldn't be reached for it. |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:129 | \(count) on Today | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:191 | Open strand \(strand.title) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:206 | On Today | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:226 | Opens the item on Today | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:330 | 1 audit finding | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandOpener.swift:331 | \(strand.findings.count) audit findings | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:40 | Most recent | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:41 | By group | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:42 | Tree | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:111 | Dormant | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:234 | in \(parentTitle) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:239 | \(descendants) inside | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:260 | \(next.id) \(next.text) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:266 | \(head) · waits on \(waits) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:285 | \(days / 7)w | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:305 | Next: \(next) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsSort.swift:350 | Waiting on you | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:328 | (eaten at \(intent.createdAtStamp))  | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:449 | That item isn't in the day file any more, so this couldn't be applied. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:451 | Today moved on; item not found. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:453 | The day was rebuilt, so there was nothing left to reorder. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:455 | The day file changed while this was being sent, so it wasn't applied. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:457 | The day had already started without this, so it wasn't run again. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:459 | The day file was being rewritten while this was sent, so it wasn't applied. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:461 | The bridge refused this change. | Jesse didn't accept this change. |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:463 | This was saved without an item to apply it to. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:465 | This log was saved empty, so there was nothing to send. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:467 | Process updates can't be replayed — run it again from the day. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/IntentReplayer.swift:486 | I completed \"\(lead)\" on \(dayDate) at \(createdAtClock) (logged offline) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayBadgeFilter.swift:170 | Today | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayBadgeFilter.swift:171 | Work | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailModel.swift:145 | This item doesn't link a note, so there's nothing more to read. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailModel.swift:147 | This item links a note that isn't in the vault yet. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayDetailModel.swift:149 | There's no note behind this item. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayReorder.swift:82 | The day's standing item stays where it is — it sits above every section by design. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayReorder.swift:85 | Nothing can move above the day's standing item. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayReorder.swift:88 | Items can only be dragged within their own section, or into Do Now. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayReorder.swift:91 | That row moved while you were dragging it. Nothing was changed. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayReorder.swift:96 | This section is sorted on screen, so a drop here has no position in the file. Switch it back to file order to reorder it. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:103 | Can't reach the bridge | Can't reach Jesse |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:108 | You're offline | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:109 | This device hasn't loaded the strands yet, so there's nothing to show. They'll be here the next time the bridge is reachable. | This device hasn't loaded the strands yet. They appear once Jesse can be reached. |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:155 | No strands yet. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:157 | A strand is one long running piece of work, with a status note under Strands in the vault. None are active right now. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:256 | Expand / Collapse | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:432 | Opens the project | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:593 | Expand / Collapse | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:631 | line \(line) | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:641 | 1 finding / \(strand.findings.count) findings | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:643 | Found by the nightly audit of the Strands notes. Each one names something in the note that is no longer true. | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:649 | Done | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:691 | Done | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:698 | Read from the bridge, because this device has no copy of the vault holding this note. Point Jesse at the Obsidian folder in Settings to tick its boxes here. | Read from Jesse, because this device has no copy of this note's vault. To tick its boxes here, pick the Obsidian folder in Settings. |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:717 | Order | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/StrandsListView.swift:729 | Order the strands: \(selection.label) | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/EvidenceSheet.swift:44 | Completing | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/EvidenceSheet.swift:53 | What did you do? (optional) | kept: field |
| JesseKit/Sources/JesseTodayDisplay/EvidenceSheet.swift:64 | \(Self.maxCharacters - trimmed.count) characters left | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/EvidenceSheet.swift:76 | Done, no note | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/EvidenceSheet.swift:84 | Done with note | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/EvidenceSheet.swift:90 | Cancel | kept: passes |
| JesseKit/Sources/JesseTodayDisplay/TodayReportRow.swift:62 | Seen / Unseen | kept: accessibility |
| JesseKit/Sources/JesseTodayDisplay/TodayReportRow.swift:63 | Marks this as seen | kept: accessibility |
| JesseKit/Sources/JesseAsk/Ask.swift:197 |  — the totals above still count all of them | kept: passes |
| JesseKit/Sources/JesseAsk/Ask.swift:200 | \(hidden) more \(noun) not listed\(tail) | kept: passes |
| JesseKit/Sources/JesseAsk/Ask.swift:209 | \n(snapshot truncated here to fit — ask for any part of it in full) | kept: passes |
| JesseKit/Sources/JesseAsk/Ask.swift:283 | \n\nIf you need more than this, these are what it goes by:  | kept: passes |
| JesseKit/Sources/JesseAsk/Ask.swift:297 | Ask about \(subject) | kept: passes |
| JesseKit/Sources/JesseAsk/Askable.swift:142 | Copy | kept: passes |
| JesseKit/Sources/JesseAsk/Askable.swift:163 | Ask | kept: passes |
| JesseKit/Sources/JesseAsk/Askable.swift:165 | Ask Jesse about this page | kept: passes |
| JesseKit/Sources/JesseAsk/Askable.swift:166 | Ask about this page | kept: accessibility |
| JesseKit/Sources/JesseNetworking/Attachment.swift:125 | images, PDF, Word, PowerPoint, text, CSV or Excel | kept: passes |
| JesseKit/Sources/JesseNetworking/Attachment.swift:132 | You can attach at most \(maxCount) files. | kept: passes |
| JesseKit/Sources/JesseNetworking/Attachment.swift:135 | “\(candidate.filename)” isn’t a supported type (\(supportedKinds) only). | kept: passes |
| JesseKit/Sources/JesseNetworking/Attachment.swift:138 | “\(candidate.filename)” is too large (max \(maxBytesPerFile / 1_048_576) MB per file). | kept: passes |
| JesseKit/Sources/JesseNetworking/Attachment.swift:142 | Attachments exceed the \(maxBytesTotal / 1_048_576) MB total limit. | kept: passes |
| JesseKit/Sources/JesseNetworking/Attachment.swift:167 | That file type isn’t supported (\(AttachmentLimits.supportedKinds) only). | kept: passes |
| JesseKit/Sources/JesseNetworking/Attachment.swift:204 | \(fallbackName) \(existing.count + 1).\(ext) | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:25 | last updated just now | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:28 | last updated \(minutes) minute\(minutes == 1 ? "" : "s") ago | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:32 | last updated \(hours) hour\(hours == 1 ? "" : "s") ago | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:35 | last updated yesterday | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:36 | last updated \(days) days ago | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:37 | last updated more than a week ago | kept: passes |
| JesseKit/Sources/JesseNetworking/OfflineStamp.swift:46 | \(lead) — \(age). | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:261 | about \(amount) this month / \(amount) this month | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:272 | \(shortLabel($0.label)) \(percentText($0.usedPercent)) | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:284 | \(window.label) \(percentText(window.usedPercent)) | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:291 | resets now | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:296 | resets in \(days)d \(hours)h | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:297 | resets in \(hours)h \(mins)m | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:298 | resets in \(mins)m | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:305 | updated \(secs)s ago | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:306 | updated \(secs / 60)m ago | kept: passes |
| JesseKit/Sources/JesseNetworking/Quota.swift:307 | updated \(secs / 3600)h ago | kept: passes |
| JesseKit/Sources/JesseNetworking/WireTypes.swift:313 | Blocked from writing a file… | kept: passes |
| JesseKit/Sources/JesseNetworking/WireTypes.swift:315 | Blocked from using \(Self.showable(name))… | kept: passes |
| JesseKit/Sources/JesseNetworking/WireTypes.swift:332 | Using \(Self.showable(name))… | kept: passes |
| JesseKit/Sources/JesseNetworking/WireTypes.swift:1289 | not configured | kept: passes |
| JesseKit/Sources/JesseNetworking/StrandsProviding.swift:108 | Etag | kept: passes |
| JesseKit/Sources/JesseNetworking/ModelSelection.swift:17 | \(label) — \(reason) | kept: passes |
| JesseKit/Sources/JesseNetworking/ModelSelection.swift:175 | \(base) · \(chosen) | kept: passes |
| JesseKit/Sources/JesseNetworking/ModelSelection.swift:374 | Working… this model replies all at once | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseBridgeClient.swift:671 | Etag | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseBridgeClient.swift:877 | Couldn't reach the bridge. | Couldn't reach Jesse. |
| JesseKit/Sources/JesseNetworking/JesseBridgeClient.swift:1013 | Jesse couldn't complete that. | kept: passes |
| JesseKit/Sources/JesseNetworking/FrugalPolicy.swift:101 | You’re on cellular, so Jesse is sending smaller photos, checking for the reply less often, and reusing the health summary it already has. | kept: passes |
| JesseKit/Sources/JesseNetworking/FrugalPolicy.swift:103 | Low Data Mode is on for this network, so Jesse is sending smaller photos, checking for the reply less often, and reusing the health summary it already has. | kept: passes |
| JesseKit/Sources/JesseNetworking/FrugalPolicy.swift:105 | Frugal mode is switched on in Settings, so Jesse is sending smaller photos, checking for the reply less often, and reusing the health summary it already has. | Use less data is on in Settings, so Jesse is sending smaller photos, checking for the reply less often, and reusing the health summary it already has. |
| JesseKit/Sources/JesseNetworking/TodayProviding.swift:346 | Etag | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayProviding.swift:380 | Your bridge didn't recognise that action. Update it and try again. | kept: exempt |
| JesseKit/Sources/JesseNetworking/Provenance.swift:109 | ⚠️ citations unverified — the hosted assistant was unavailable, so this local answer  | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:110 | was delivered without a passing citation check. Double-check anything important. | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:162 | Queued for verify | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:168 | Local | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:209 | model \(model) | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:210 | cost \(costLabel) | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:211 | citations unverified | kept: shared |
| JesseKit/Sources/JesseNetworking/Provenance.swift:212 | usage near limit | kept: shared |
| JesseKit/Sources/JesseNetworking/ReminderNotification.swift:38 | Snooze \(snoozeMinutes) min | kept: passes |
| JesseKit/Sources/JesseNetworking/ReminderNotification.swift:199 | reminder \(action.reminderId, privacy: .public) action not delivered (\(error.localizedDescription, privacy: .public)) — queued for the next recovery | kept: passes |
| JesseKit/Sources/JesseNetworking/ReminderNotification.swift:203 | reminder \(action.reminderId, privacy: .public) action not delivered (\(error.localizedDescription, privacy: .public)) — retrying once | kept: passes |
| JesseKit/Sources/JesseNetworking/ReminderNotification.swift:208 | reminder \(action.reminderId, privacy: .public) action not delivered on retry (\(error.localizedDescription, privacy: .public)) — dropped | kept: passes |
| JesseKit/Sources/JesseNetworking/ReminderNotification.swift:232 | reminder \(action.reminderId, privacy: .public) is unknown to the bridge — dropped | kept: exempt |
| JesseKit/Sources/JesseNetworking/ReminderNotification.swift:235 | reminder \(action.reminderId, privacy: .public) action refused (\(status)) — dropped | kept: passes |
| JesseKit/Sources/JesseNetworking/PasteAttachment.swift:29 | pasted-\(formatter.string(from: date)).\(ext) | kept: passes |
| JesseKit/Sources/JesseNetworking/StrandsSnapshot.swift:42 | \(code)\|\(line ?? 0)\|\(message) | kept: passes |
| JesseKit/Sources/JesseNetworking/StrandsSnapshot.swift:356 | Strands | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseError.swift:22 | Set the laptop host and token in Settings. | Set the host and token in Settings. |
| JesseKit/Sources/JesseNetworking/JesseError.swift:24 | Couldn't find host “\(h)”. Check the tailnet name in Settings — just the host, no http:// and no port. | Couldn't find host “\(h)”. Check the host in Settings: the name only, no http:// and no port. |
| JesseKit/Sources/JesseNetworking/JesseError.swift:26 | Reached DNS but couldn't connect to “\(h)”. Is the Jesse bridge running and is the port right? | Found “\(h)” but couldn't connect. Check that Jesse is running there and the port is right. |
| JesseKit/Sources/JesseNetworking/JesseError.swift:28 | “\(h)” didn't respond in time. | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseError.swift:30 | iOS blocked the HTTP connection to “\(h)” (App Transport Security). | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseError.swift:35 | The connection dropped before the reply came back. It's still being held — tap Re-check to pick it up. | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseError.swift:39 | Server error \(code): \(body) | kept: passes |
| JesseKit/Sources/JesseNetworking/JesseError.swift:41 | Couldn't read Jesse's reply. | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:316 | Work mail | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:317 | Personal mail | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:318 | Fastmail | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:319 | Slack | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:322 | Other | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:407 | What it is | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:408 | Where it came from | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:409 | Due | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:410 | Priority | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:411 | Done so far | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:412 | Done means | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:413 | Who knows more | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:453 | Not recorded. | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayItemDetail.swift:590 | Etag | kept: passes |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:312 | Set the bridge host and token in Settings. | Set the host and token in Settings. |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:314 | Couldn't reach \(host). | kept: passes |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:316 | The bridge rejected the token — check it in Settings. | Jesse didn't accept the token. Check it in Settings. |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:318 | The bridge doesn't have \(filename). It may have been produced by a different bridge. | Jesse doesn't have \(filename). |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:320 | \(filename) is no longer stored on the bridge. | Jesse no longer has \(filename). |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:322 | Couldn't read \(filename). | kept: passes |
| JesseKit/Sources/JesseNetworking/ArtifactCache.swift:324 | The bridge returned \(code) for \(filename). | Jesse returned \(code) for \(filename). |
| JesseKit/Sources/JesseNetworking/TodayDayGuard.swift:53 | The day file has moved on since you made that change, so it wasn't applied. | kept: passes |
| JesseKit/Sources/JesseNetworking/TodayDayGuard.swift:55 | The day file is now \(liveDate), so that change wasn't applied to it. | kept: passes |
