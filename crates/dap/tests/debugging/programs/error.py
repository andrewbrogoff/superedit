# Handles its first error, but not the second one, which comes from the same place.
import json


def fail(text):
    return json.loads(text)


try:
    fail("caught")
except ValueError:
    print("went on")
fail("[")
