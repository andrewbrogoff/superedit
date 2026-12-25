import json


def fail(text):
    return json.loads(text)


try:
    fail("caught")
except ValueError:
    print("went on")
fail("[")
