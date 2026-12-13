# Chat and phone notifications

Audience: players and admins.

Open **Chat** beside the online players at the top of the Library. The room is
shared with group members who have chat access. Enter sends a message.
Shift+Enter adds a line. The arrow inside the message box also sends. Messages can contain up to
280 characters; a small count appears near the arrow for the last 40 characters.
Use the smiley beside the send arrow to pick emoji. Search matches parts of names
and keywords (two or more characters); categories, skin tones and frequently used
choices are also available. Selecting inserts at your cursor without sending.
Escape closes the picker first. The **Screenshots** tab attaches a saved game
screenshot; selecting one does not send it. Add a message, or send the image on
its own. Tap a thumbnail in chat to open the full image. Links remain plain text.

## Game screenshots

In fullscreen, swipe down starting just inside the game's top edge to reveal the
title bar. With a mouse, move the pointer to the top edge. Use the camera
beside **Fullscreen** to capture the game. In the browser's
sharing prompt, choose that game's tab. Infuser captures just the game area,
stops sharing immediately, and saves a compressed image to your current profile.
It does not record audio or post the image automatically. Capture currently needs
a desktop browser with tab cropping, such as Chrome or Edge. Unsupported browsers
show a message; you can still view and attach existing screenshots on your phone.

In chat, **Emoji → Screenshots** shows your latest ten captures. Older chat
attachments expire as you take new screenshots. The message text stays.

To react to a game, pick an emoji. Write a note beside it or use **Add
screenshot**. Tap the chosen emoji to change it while keeping your draft.
Each reaction can keep one screenshot for as long as it is attached, even
after ten newer captures. You can replace or remove it when editing the reaction.

Screenshots are private until you attach them. Attached images follow the same
group and visit access rules as their message or reaction. Guest-mode captures
belong to the signed-in profile; switching profiles gives you a separate collection.

## House calls

When your group has enabled house calls for your profile, the attachment picker
also shows **House calls**. Tap an image to post its card immediately; your text
and screenshot draft stay in place. The group's configured ntfy action runs
when that image is outside its shared cooldown and the group's quiet hours.
Otherwise the card still posts normally. A queued action gives people currently
viewing chat a brief confetti burst, respecting reduced motion. Opening history,
reloading or returning to a hidden tab does not replay it.

Group admins configure this under **Admin tools → House calls**. Set the ntfy
topic URL with **Replace**; it is stored privately and shown afterward only as
**set** or **not set**. **Clear** removes it. Enable the images you want, choose
labels, an ntfy tag, an optional message, cooldown minutes and the profiles that
may send each one. Save your changes. Without a topic URL or enabled images,
there is no House calls tab. Images ship with Infuser updates; there are no uploads.

The tag is a fixed identifier for a smart-home or webhook rule, separate from the
message text. For example, use tag `INFUSER_TIME` and message
`{{profile}} says it is Infuser time`. The sending profile's display name replaces
`{{profile}}`; other text is sent literally. The receiving automation can match the tag and
use only ntfy's `message` field for a group alert. Infuser adds no prefix or
status text. Messages are limited to 4 KiB after expansion.

Admins can enable **Quiet hours**, select start and end times and a time zone.
The window repeats daily and can cross midnight. The start is inclusive and the
end exclusive; daylight-saving changes follow the selected zone. During quiet
hours, cards still post, but no notification or confetti is triggered and the
image's cooldown is not consumed. Each group has its own topic, allowed profiles,
cooldowns and quiet hours, even when groups use the same images.

Delivery is best effort, with a short timeout and no automatic retries of
group alerts. Confetti means the notification was queued, not that the
downstream alert completed. Saving settings cancels that group's unsent queue;
an already-sent request cannot be recalled.

## Conversations

During a visit, the host room also includes its selected visitors. The Library
banner shows who is visiting. Visitors can read messages from their admission
onward until the visit ends. Hosts keep that conversation afterward; returning
visitors start a new chat window.

Close chat with Escape or a click outside; on phones, use the floating **×** in the
upper-right corner. Your draft stays while the page is open. If sending fails, retry without
retyping. The badge counts unread messages. Reading older messages keeps your place; **New messages ↓** returns
to the latest ones.

On desktop, speech tails point to the pictures of people whose messages are
visible as you scroll. Your profile control stays in place. Phones use the
space for the conversation instead.

Small portraits below a message show who has read that far. A message counts
when it appears in open chat on a visible page. Your own marker is visible
to others. Reading on another device advances it too. Scrolling back never
moves it backward.

You can remove your own messages; admins can remove anyone's. On a phone,
press and hold a message to open its actions. With a mouse, hover over its bubble
to reveal Delete; it becomes clickable after half a second. Keyboard users can
focus a message and press Shift+F10 for its actions. Chat keeps
recent conversation for up to seven days. Older messages may disappear sooner
as the room fills up; it is not a permanent archive.

## While playing

Other players’ messages appear briefly and silently over a web game.
Use the chat bubble in the game header to mute previews for that window.
Each new window starts unmuted. Alerts on this device stay quiet for that
profile while the game is visible, even if previews are muted. Guest launches and
profiles with limited communication do not receive previews.

## Voice chat

If voice is available, use the headset beside **Chat** to join or leave.
Allow microphone access when prompted. Use the arrow for the mixer. Adjust
your microphone gain or mute yourself. Changing a friend's volume affects
only what you hear. Deafen to stop hearing the room.

Keep the Library tab open. Launching a game in a new tab keeps the call
running. If the browser blocks a controller launch during a call, press
**Play** with the mouse or keyboard. A signed-in web game can control the
Library call from its header. Refreshing or leaving the Library ends the call.
Phones can suspend audio in background tabs.

## Install on your phone

Open your picture → **User settings → Notifications & app** and choose
**Install Infuser**, or use the browser menu. On iPhone/iPad, use **Share →
Add to Home Screen** and open the new icon. This installs the website.
[Infuser Play](play-updates.md) launches desktop games.

In the same settings, enable **Group Chat notifications** on each device.
Permission is requested only after that tap. On iOS/iPadOS, this requires the
Home Screen app (16.4 or later). If permission was denied, change it in the
browser/device settings before trying again. Turn the same switch off to stop
alerts on that device. Signing out unsubscribes that browser too.
On Android, the browser manages the system notification channel.

New subscriptions use **Sound: device default**. If you already had alerts on,
they stay quiet until you tap **Sound: quiet** in notification settings to switch.
Tap the sound setting again to change it back. **Send test notification** sends
one alert to this device. It does not post to chat.

With device sound on, the first incoming alert can ring. A burst shares one
notification and stays quiet until five minutes pass without another message.
Alerts are quiet while you are reading chat on that device. Your phone controls
the tone, volume and Focus or Do Not Disturb settings.

Alerts work while the Library is closed. The lock screen shows a link to group
chat without message text. Tapping opens chat. Arrival preserves fullscreen.
Delivery is best-effort and subject to the browser, OS notification settings and
network availability. No alerts for your own messages or groups you cannot access.
An active visit also allows alerts from its host room; queued alerts are checked
again before sending. Already delivered notifications cannot be recalled.
Offline, Infuser shows a reconnect page. Installing it does not download games or
saves for offline play. Routine website updates wait for you to finish a voice call or chat draft before
refreshing the Library. In a game, the header lets you know when an update will
be ready the next time you open it.
