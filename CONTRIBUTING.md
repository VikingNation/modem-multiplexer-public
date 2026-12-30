# Contributing

Thanks for your interest in the Modem Multiplexer. It's a beta project at present, and the plan is
to have the first official release in January 2027. Here is what to expect from the project.

## Bug reports: yes, please

Testing on real stations is the most useful thing you can do. Open an issue with the **Bug report**
form: it's short, and only asks you to say what happened and which version of the mux you have.
Attach the traffic log if you can; it's often what finds the cause. Section 11 of the [user guide](docs/06-user-guide.md) says more.

Before you attach logs, look through them: they record the callsigns you worked and the text of
your messages. Please sanitize logs before attaching them to an issue. If that isn't possible,
say so in the issue, and you can email me the log.

Problems that also happen without the multiplexer (VarAC, VARA, Mercury or Data2G on their own)
belong with those programs' authors. I'm interested in hearing about these, but if a problem turns
out to be in one of those programs, I may recommend that you open a bug report with its author.

## New modems

Would you like a modem added? [Testing a new modem and submitting it](docs/10-testing-new-modems.md) explains how to
check that it can work, which tests to run, and what to send.

## Ideas and feature requests

Welcome as issues. Say what you're trying to do on the air, not only the feature you have in mind.
Features will be evaluated against the goals of the project to decide whether they're in scope.

## Pull requests

**Not being accepted yet.** While the program is in beta, changes are made here and tested on
a bench first. If you've found a fix, please describe it in an issue (a short code snippet there is
fine), and it may be worked in. Pull requests opened anyway may be closed without review.

If you have developed some changes and would like them added, please reach out to me, and we can
work out how to get them into the project.

## Testing on the air

I encourage operators to coordinate through email, chat, Winlink, VarAC and so on to schedule
testing. Using VarAC or Safecomlink (VMails, broadcasts and QSOs) in the main calling area to find
people who would like to test is encouraged. This also helps get the word out about new modems and
the Modem Multiplexer.

The Modem Multiplexer is for trying out experimental modems. Please follow the Amateur Radio Safety
Foundation's request: test **peer-to-peer only**, with another operator, on authorized frequencies
**away from the Winlink RMS gateway and ACDS sub-bands**. See the
[request in the README](README.md#request-from-arsfi-for-testing).

Irad Deutsch (4Z1AC), the developer of VarAC and Safecomlink, has pointed out to me that VarAC's
20 m calling frequency can be very busy. I recommend using the frequencies in the proposed band
plan below for testing.

## Proposed band plan

I have proposed the [Modem Multiplexer band plan](docs/modem-mux-frequency-plan.png) to help
minimize the impact on Winlink RMS, VarAC and Safecomlink while new modems are being tested. It
provides three slots for testing 500 Hz modems and two slots for 2800 Hz modems. The plan is
outside the ACDS sub-bands and between the VarAC and Safecomlink slots.

The band plan is also available as a text file, in the format VarAC and Safecomlink use, so you
can add these slots to their frequency drop-down lists: download
[modem-mux-frequency-plan.txt](docs/modem-mux-frequency-plan.txt), add its lines to the program's
frequency file, and restart VarAC or Safecomlink.

## Response times

Issues are read, and my goal is to reply within a day.
