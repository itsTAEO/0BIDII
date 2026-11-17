"""0BIDII Link: the everyday-driver side of 0BIDII.

Brings back what HondaLink's free "Link" tier used to show (fuel, range, mileage,
oil life, warning lights, battery), read from the car instead of Honda's servers,
and serves it to a phone.

- reader.py    the small read-only interface the Link features need from the adapter
- status.py    fuel level, range, odometer, check-engine light, 12 V battery
- oil_life.py  an oil-life estimate you calibrate against the dash
- did_hunt.py  a read-only scanner that hunts for Honda's own oil-life value
- store.py     what Link remembers between runs (~/0BIDII/link/state.json)
- monitor.py   keeps the status fresh while 0BIDII is connected
- server.py    the phone app: on your Wi-Fi, as a headless car box, or as a relay

Nothing in here can write to the car. Every request goes through ELM327.query(),
0BIDII's read-only choke point; the Link server has no route into service.py.
"""
