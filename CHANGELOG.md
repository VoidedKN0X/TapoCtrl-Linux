# Changelog

What changed in each release of TapoCtrl for Linux, newest first. Every release on the [Releases page](https://github.com/VoidedKN0X/TapoCtrl-Linux/releases) has the same notes, with the download and its SHA-256.

This file follows the release list in the app's AppStream metadata (`data/com.vknxworks.TapoCtrl.metainfo.xml`), which is what GNOME Software shows.

## v1.0.24 (2027-01-01)

**Fixed**

- With the phone on its side and the keyboard open there is only a low strip left for the app. The field you type in now stays in sight there in more cases, also with very large text
- Brightness, colour and colour temperature: a finger that goes up or down over a slider now scrolls the page. Before, it also changed the value, and the lamp changed along with it
- A file of the app that is read at the very moment it is saved for the first time no longer counts as damaged
- A newer library for the connection with the phone's keyring, where the app keeps its keys

Tested on a PC with the phone's system and made-up devices: a lamp moved to a new room, its effect and brightness set by tap and by drag, a finger that scrolls past the sliders, the electricity price, the settings and the energy saved to files; 400 starts with and without a PIN. On a Fairphone 6: the update from 1.0.23 with a PIN, a wrong and the right PIN, five starts while locked. Not tried: real Tapo devices.

## v1.0.23 (2026-12-31)

**Fixed:** **The electricity price.** A price typed wrong, like 0,3x, was cut to 0,3 and saved without a word. Now such a text is marked in red, and it can't be saved until it's right; a comma and a point are both the decimal point. The Settings page shows the new price and currency at once. If you typed a price in TapoCtrl, look at it once.

After a window to save a file (the energy as CSV, your settings), the app could now and then close by itself; that is fixed. With the phone on its side and back upright, a large number no longer keeps the window too wide.

Tested on a PC with the phone's system and made-up devices: a wrong and a right price typed key by key, a device renamed, moved to a new room, its light, timer and effect settings changed, each looked at again after a restart; the energy of a day and the settings saved to a file and the files read; the account saved and forgotten; a device removed and added again, also found by the search; 400 starts with and without a PIN. On a Fairphone 6: the update from 1.0.22 with a PIN, a wrong and the right PIN, the price. Not tried: real Tapo devices.

## v1.0.22 (2026-12-30)

"Forgot PIN?" now erases only once your phone's keyring is open. The keyring can ask for its password first, and that question can stay up for two minutes; before, your devices and settings were already deleted while it waited (found by reading). Close the question, leave it unanswered or answer the phone's own question with no, and nothing is touched: the page says the lock is still on. On a screen 360 px wide with text at 1.3 times, a device that gives no answer no longer makes Home wider than the screen in German: its state goes over two lines. Checked on a Fairphone 6 with made-up data and a test build of the same code: updated from 1.0.21 with a PIN, a wrong PIN refused, the right one opens, five locked starts in a row, and "Forgot PIN?" to its end. On a PC with the phone's system: every file compared before and after for each of those answers, and the pages in German and French on a window 360 px wide.

## v1.0.21 (2026-12-30)

With large text, the grey hint in an empty field stays whole: its letters get smaller or its text is shorter; before, its end was cut off. A row's present value (Last state) no longer breaks in the middle of a word, a device whose model isn't known shows its address once instead of twice, and a power strip that answers only for its sockets no longer says that its state is unknown. The page behind the profile button is called You, as in the other Ctrl apps. Dragging on a text that can be marked should now scroll the page (not tried with a finger). Checked on a Fairphone 6 with made-up data and a test build of the same code: updated from 1.0.20 with a PIN, PIN changed, after a restart the old one is refused and the new one opens, and the You page and the page for adding a device opened. On a PC with the phone's system: every page in German and French at twice the text size, and 100 starts with and without a PIN. Not tried: turning the phone itself, a real finger.

## v1.0.20 (2026-12-30)

With the phone on its side, the page for your PIN goes back to its top after a wrong PIN, so you see "Wrong PIN" or how long to wait. Before, that text stayed out of sight when you had scrolled down to the lower digits. When the phone asks for the keyring's password while the app is locked, you can type your PIN meanwhile: the page says that it waits and opens by itself once you've answered. While the keyring hasn't answered, the device list waits and comes by itself; "Start empty" is no longer offered then. "Try again" asks the keyring again. When you close the question for the phone's password after "Forgot PIN?", TapoCtrl says that nothing was deleted and you can go on with your PIN. With very large text, titles and headings stay whole and the energy page fits the screen. Checked on a Fairphone 6 with made-up data and a test build of the same code: updated from 1.0.19 with a PIN, a wrong PIN refused, PIN changed, after a restart the old one is refused and the new one opens. On a PC with the phone's system: the lock page on its side at two text sizes with wrong PINs, the wait and the right PIN, the PIN typed while the keyring's question is up, a keyring that answers late, "Forgot PIN?" refused and closed with a stand-in for the phone's password, the pages in very large text, and 100 starts with and without a PIN. Not tried: turning the phone itself, a real finger, real Tapo devices.

## v1.0.19 (2026-12-29)

Large text: the state on a device's tile ("No answer", "Older firmware", "Check certificate") could be cut off, run into the device's name, or make the home page wider than the screen. Now it stands whole on one line, or breaks between words. Short messages such as "Account saved" stay on one line. In a low window (the phone on its side, with the keyboard open) empty pages stay whole, and the field you type in stays readable and comes back into sight when you turn the phone. Tested on a PC with the phone's system: every state in English, Dutch, French and German, at three text sizes, upright and on its side. The update from 1.0.18 with an app PIN, a change of the PIN and a restart were also checked on a Fairphone 6. Not tried: real Tapo devices.

## v1.0.18 (2026-12-28)

Large text: on the page of a plug the energy tiles stand below each other instead of making the page wider than the screen, the setting for after a power cut shows its whole value, and long answers of a question take a second line. If you close the keyring's password prompt, "Try again" now brings it up again; before, it did nothing until the next start. The key your sign-in and device list are encrypted with is read back from the keyring before it is used. A rare case in which the app wouldn't have opened is gone; it was found by reading the code and never seen in TapoCtrl. Tested on a PC with the phone's system, with made-up devices: the closed prompt, the device list staying on the disk while the keyring doesn't answer, large text, turning the screen. On a Fairphone 6: large text on the page of a plug, and the update from 1.0.17 with an app PIN, with a change of the PIN and a restart. No real Tapo device was used.

## v1.0.17 (2026-12-28)

The page of a light no longer jumps to the top when you tap a preset further down.

## v1.0.16 (2026-12-27)

The Power button on a device's tile opened the device and switched nothing. It switches again, and a tap beside it still opens the device. (Tried on a Fairphone 6 and on a PC with the phone's system, with made-up devices; not with a real Tapo device, and the list layout on the PC only.)

## v1.0.15 (2026-12-27)

Setting an app PIN while the phone locked at that moment could leave the app lock off. It stays on now, and your Tapo sign-in is encrypted with it at the next unlock. (Seen on a Fairphone 6, with a stand-in for the phone's lock signal.)

- Leaving Settings while TapoCtrl asked for your finger could still turn fingerprint unlock on. The question now ends when you leave the page. (Seen on a Fairphone 6 with a stand-in fingerprint reader; not tried with a real finger.)

Pages with very large text were looked at on a PC with the phone's system only.

## v1.0.14 (2026-12-27)

**Better:** - When a device or hub refuses the sign-in, the app no longer sends the same sign-in again by itself. The page says so, and it is sent again after a refresh by hand or a sign-in saved anew.
- A switch or button you hold while the page refreshes is no longer replaced under your finger.
- A setting that can't be saved, for example because the storage is full, is said instead of being lost without a word.
- Pages and buttons no longer run off the screen with very large text in German and French, and longer descriptions aren't cut off after a few lines.
- The dots of a long PIN stay on the screen.
- A screen reader reads the delete key of the PIN pad by its name.
- The corners of a long message no longer cut into its words.
- Files you save are written whole: when that fails, the file from before stays. (Found by reading the code.)

Security: stricter checks when you change the PIN, turn on the fingerprint or turn off the app lock. The PIN page opened from Settings has a back button.

Tried on a Fairphone 6 with made-up devices and a stand-in fingerprint reader, with the update from 1.0.13; the PIN, the sign-in and the settings stay. French, and the names for a screen reader, on a PC with the phone's system. Not tried with real devices or a real finger.

## v1.0.13 (2026-12-25)

**Fixed:** Export settings could write a file without your devices while the device list couldn't be opened, for example when the phone's keyring didn't answer. Now nothing is exported then, and the app says why. If you exported a settings file while your devices weren't showing, make a new one.

Seen on a Fairphone 6 with made-up devices and a silent keyring. Not tried in this version: an export that goes through. Not tested: real Tapo devices.

## v1.0.12 (2026-12-25)

**Fixed:** a list of devices, settings, the Tapo account or the app lock's state that couldn't be read is no longer taken for empty and written over. It's kept aside and you're told once.
**Fixed:** when the phone's keyring doesn't answer or the storage is full, TapoCtrl says that something isn't saved or removed yet, and saves it as soon as that works. Before, a device added at such a moment could be gone after closing the app.
**Fixed:** the PIN keys no longer move when the text above them changes or goes.
**New:** a short vibration for PIN keys, switches and another tab, and a firmer one for a wrong PIN. It follows the phone's own feedback setting and makes no sound.
Seen on a Fairphone 6 with made-up devices: an update from 1.0.11 with a PIN, damaged files, a keyring that was silent and then answered, adding a camera with a test picture, and its picture before and after leaving the app. Not tried: real Tapo devices, a full storage, and feeling the vibrations.

## v1.0.11 (2026-12-24)

**Fixed:** Turning off the app lock while your phone's keyring doesn't answer now leaves the lock on and says so. Before, TapoCtrl could come back locked with no PIN that opened it, and you had to enter your Tapo account and add your devices again. A keyring that doesn't answer no longer counts as a wrong PIN either. After wrong PINs, a wait that is over no longer starts again when you open TapoCtrl again.

## v1.0.10 (2026-12-24)

**New:** a camera's picture fills the screen with one tap, with pinch to zoom; a temperature and humidity sensor shows its last 24 hours as a graph. Pull down to refresh now also works when your devices fit on one screen.

## v1.0.9 (2026-12-23)

"Forgot PIN?" erases your Tapo account and devices before the lock comes off, and finishes at the next start if it was interrupted. The energy tiles fit the screen in every language at large text, taps during a refresh are no longer lost, and the texts say correctly where the keys are kept on Linux.

## v1.0.8 (2026-12-22)

**New:** A camera's page now shows its live picture, straight from the camera on your network (no cloud and no separate camera account), in HD or SD. It plays only while you look at it and stops when you leave the page or switch apps; with privacy mode on nothing is connected. After adding a camera you see its picture once to confirm it is the right one. Checked with a stand-in camera only: please tell me how it does with yours. The app now also needs the phone's video plugins (installed automatically).

## v1.0.7 (2026-12-22)

With the app lock on, your saved Tapo account is now encrypted with the lock as well, so it cannot be read while TapoCtrl is locked (it was only protected by the keyring before). Nothing changes when you unlock: your devices are there as before. Long messages wrap instead of being cut off.

## v1.0.6 (2026-12-18)

The app lock is harder to get around: it stays on when its settings file is removed, the wait after wrong PINs survives a restart, the app locks when the phone's screen locks, and Forgot PIN asks for the phone's password first. Messages appear above the tab bar.

## v1.0.5 (2026-12-16)

Final review on a real phone: layout and text fixes (labels no longer cut off, in all four languages), lower idle CPU use where found, and screenshots for GNOME Software. Details in the commits.

## v1.0.4 (2026-12-15)

Full review: memory leaks fixed, lower idle battery use, smoother scrolling with the Android blur, text grows with the system text size, no keyboard popping up on page open, a "Run in the background" switch where the app can run in the background, translations and dates in your language, and many smaller look and stability fixes.

## v1.0.3 (2026-12-14)

Screens line up with the Android app: content and top bars 20 px from both edges, no doubled top bar padding.

## v1.0.2 (2026-12-14)

The Ctrl Tonal look of the Android app: colours from one tone (colour from the system accent by default), floating tab bar, Home ring with sweep and glow, new cards and top bars, the current disco easter egg, new app icon, system fonts. Device status words are no longer cut off.

## v1.0.1 (2026-12-14)

Device grid, profile and energy chart fit the screen in French and Dutch; Source code and Report a bug link to this repo.

## v1.0.0 (2026-12-14)

First release.
