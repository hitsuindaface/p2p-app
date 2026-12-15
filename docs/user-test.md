# User test with SUS

**Criterion C4 (user part):** five users each add a contact, verify it and send
a file in under 3 minutes, and their average System Usability Scale (SUS)
score is 68 or higher.

## Setup

- Two laptops with the desktop app from the latest `main`, on the same network.
  One is the participant's, the other is run by a team member (the "contact").
- A small file on the participant's desktop, for example `holiday.jpg`.
- A stopwatch, this page printed or on a second screen, and the answer sheet
  (one row per person in `docs/results/user-test.csv`).
- Participants who have not seen the app before. Five people.
- Before each participant, start the app on their laptop with a new profile
  (`p2p-desktop --profile p1`, then `p2`, ...) and unlock it: since pull
  request #18 the first launch asks for a name and a passphrase of at least 8
  characters. Do this yourself, so the stopwatch measures only the three
  tasks, and so nobody sees the previous person's contact.

## Consent

Read this to each participant before you start, and only go on if they agree:

> We are testing our app, not you. If something is hard, that is the app's
> fault, and it helps us to see it. We will time how long the tasks take and
> ask you ten short questions afterwards. We write down a number for you (P1,
> P2, ...), the time, and your answers; not your name. You can stop at any
> time without giving a reason. Is that all right?

Write down "yes" next to the person's number. Do not record video or audio.

## The three tasks

Give the participant the tasks on paper, all three at once. Do not help or
explain unless they are stuck for more than a minute; if you help, write it
down.

1. **Add a contact.** "Find the person called `<contact's name>` and add them
   as a contact."
2. **Verify the safety number.** "Check that it is really them: compare the
   safety number with the one on the other laptop and mark them as verified."
3. **Send a file.** "Send them the file `holiday.jpg` from your desktop."

## Stopwatch rule

- Start when the participant has read the tasks and touches the mouse or
  keyboard.
- Stop when the contact's laptop shows the file as received.
- **Pass:** all three tasks done in under 3 minutes (180 s) without help.
- Write down the seconds, and `finished` = `yes` or `no` (no if they gave up,
  needed help, or did not finish all three).

## The SUS questions

Right after the tasks, the participant answers the ten standard SUS questions
on paper. Each answer is 1 (strongly disagree) to 5 (strongly agree). Do not
change the wording or the order.

1. I think that I would like to use this system frequently.
2. I found the system unnecessarily complex.
3. I thought the system was easy to use.
4. I think that I would need the support of a technical person to be able to use this system.
5. I found the various functions in this system were well integrated.
6. I thought there was too much inconsistency in this system.
7. I would imagine that most people would learn to use this system very quickly.
8. I found the system very cumbersome to use.
9. I felt very confident using the system.
10. I needed to learn a lot of things before I could get going with this system.

## Results

Fill in `docs/results/user-test.csv`, one row per person:

```text
person,seconds,finished,q1,q2,q3,q4,q5,q6,q7,q8,q9,q10
P1,142,yes,4,2,5,1,4,2,5,1,4,2
```

Then:

```bash
python3 testlab/sus.py docs/results/user-test.csv
```

It prints each person's SUS score (0 to 100), the mean, and how many finished
in under 3 minutes.

**Pass:** the mean SUS is 68 or higher, and all five finished the three tasks
in under 3 minutes.

Also write down, per person, where they hesitated or made mistakes. Those notes
go in the final report next to the numbers.
