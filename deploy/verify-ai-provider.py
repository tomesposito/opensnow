#!/usr/bin/env python3
"""Manual #59 check against a shipped opensnow-mcp and a provider chosen by its owner."""

import argparse
import getpass
import json
import subprocess
import tempfile
from pathlib import Path


SAMPLE = """SELECT id, subject, ai_summarize(body) AS summary
FROM (
  SELECT id, subject, body
  FROM support_tickets
  ORDER BY id LIMIT 5
) AS sample
ORDER BY id"""


def verify(binary, url, model, credential):
    with tempfile.TemporaryDirectory() as directory, subprocess.Popen(
        [str(Path(binary).resolve()), "--local", directory],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as app:
        def call(tool, **arguments):
            request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": tool, "arguments": arguments}}
            app.stdin.write(json.dumps(request) + "\n")
            app.stdin.flush()
            reply = json.loads(app.stdout.readline())["result"]
            if reply["isError"]:
                raise RuntimeError(tool + " failed. Check the endpoint, model and credential.")
            return json.loads(reply["content"][0]["text"])

        saved = call("set_ai_provider", name="Manual check", base_url=url,
                     model=model, credential=credential)
        if saved["provider"]["enabled"] or "credential" in saved["provider"]:
            raise RuntimeError("Expected a disabled connection with no key in the response")
        call("set_ai_provider", test_only=True)
        call("set_ai_provider", enabled=True)
        call("execute_write", sql="CREATE TABLE support_tickets (id BIGINT NOT NULL, subject VARCHAR, body VARCHAR)")
        call("execute_write", sql="""INSERT INTO support_tickets VALUES
            (6,'Other','Outside the first five tickets.'),
            (5,'Delivery','The parcel arrived late.'),
            (4,'Billing','Please send a receipt.'),
            (3,'Support','Where can I find the manual?'),
            (2,'Login','Please reset my password.'),
            (1,'Export','My CSV file is empty.')""")
        result = call("query", sql=SAMPLE)
        record = call("cost_records")["records"][-1]
        usage = result["ai_usage"]
        if (len(result["rows"]) != 5 or not all(row[2] for row in result["rows"])
                or usage["calls"] != 5 or usage["provider"] != "Manual check"
                or usage["model"] != model or record["status"] != "completed"
                or record["seq"] != result["outcome"]["cost_record_seq"]
                or record["ai_usage"] != usage):
            raise RuntimeError("Expected five summaries and matching usage on one cost record")
        call("delete_ai_provider")
        app.stdin.close()
        print("PASS provider test, five summaries, five calls and matching cost record")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("base_url")
    parser.add_argument("model")
    args = parser.parse_args()
    print("This makes one test call and five summary calls on your provider account.")
    key = getpass.getpass("Provider key (press Return if none): ")
    verify(args.binary, args.base_url, args.model, key)
