<!--
What each version changes for the person who uses it. After an update the server leaves it as a note.

One section per version, the newest first. The first line says it in one sentence of at most 70 characters; the
lines after it explain. Plain words: what the person sees, not how it is built. A change that is not released yet
goes under "## next"; the release gives it its number.
-->

## 0.44.12
A new pane no longer freezes the windows when herdr-core hangs.
Before, every window could stand still for 20 seconds. Now they wait 3 seconds at most. Then the pane opens without
herdr-core, or tells you to try again. Starting an agent or a shell again in its pane no longer holds the windows up
either.

## 0.44.11
When another Mac drops out, the window says so as soon as you type.
What you typed went nowhere, and the note in the middle of the pane came only after ten seconds. Now the first key
brings it. If you do not type, a short drop still shows nothing.

## 0.44.10
Enter in the sidebar search goes to the best match, also an agent.
It always took the first space, also when you typed a word from the title of an agent. In Go to you can now mix the name
of a space and a word from a title, as in the sidebar search.

## 0.44.9
After the prefix key the lists stand still until your next key.
An agent that changed its state could move the rows between the moment you read a number and the moment you pressed it,
and you went to the wrong one. Now every row keeps its place and its number until you have pressed it, and a new row
comes last.

## 0.44.8
Herdr answers faster when you scroll, or type on a line with a link.
A step of the wheel, and a key on a line that holds a link, drew the whole screen again. Now only the lines that
changed are drawn. You notice it most with many agents open.

## 0.44.7
Herdr uses less power when many agents are open.
It read the screen and the history of every Claude pane again each time a program asked for the list of agents, and
it searched for each agent every five seconds. Now it reads only what changed, and looks whether the agent is still
there.

## 0.44.6
Herdr uses less power while your agents work.
Each turn of a spinner in the sidebar drew the whole window again, five times a second. Now only the spinner moves.

## 0.44.5
Herdr uses less power when your panes are quiet.
Once a second it searched through the programs of every pane to learn its folder. Now it does that every ten seconds,
and in between it asks only the program you are in. A new pane still opens in the folder you are in at that moment.

## 0.44.4
Ctrl+V into a pane on another Mac no longer freezes the window.
Herdr looked for a picture in the clipboard first, and everything stood still for about a quarter of a second, also
when you pasted text. Now the window goes on, and what you type meanwhile comes after the paste.

## 0.44.3
Closing panes or sending a long message no longer freezes the windows.
Before, every window stood still while herdr ended the programs of a closed space, or while an agent typed a long
message to another one. With herdr-core hanging, that could take 10 seconds.

## 0.44.2
Herdr draws and scrolls faster when many Claude panes are open.
In a test with 55 Claude panes, drawing the screen took a quarter of the time. The wait showed most when you scrolled.
Also fixed: a shortcut pressed together with a click on another machine got lost when the two machines have different
custom shortcuts.

## 0.44.1
A shortcut right after a switch now acts on the new place.
Split, close, next tab and the like wait until the pane, tab or space you switched to is there. Before, they could
still act on the one you left.

## 0.44.0
Every update now leaves a coloured note that says what changed.
It stays in the tab bar until you read it: click it, or open the notifications and press r. Your own scripts can
leave one too, with a colour, and for a pane: `herdr-max notification show "build failed" --level error --keep`.

## 0.43.1
You can type right after you click a space on another machine.
The text lands in the space you clicked, also when the connection to that machine was asleep. Before, letters got
lost or went to the pane you came from.

## 0.43.0
You can type right after you switch to another pane, tab or space.
The keys wait until the new pane is there. Before, the first ones could still go to the old pane.
