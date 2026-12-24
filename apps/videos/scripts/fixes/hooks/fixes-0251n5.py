import json
import os

import segments as seg_lib


def clip(seg, side, clip, video_id):
    with open(os.path.join(seg_lib.SCRATCH, "footage", side, f"{seg['scene']}.json")) as f:
        callouts = json.load(f).get("callouts", [])
    if callouts:
        clip["callouts"] = callouts
