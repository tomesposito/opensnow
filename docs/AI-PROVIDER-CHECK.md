# Verify AI functions once against a real provider

Issue #59 follow-up for the shipping sweep. File with the `needs-tom-local` label when the binary ships.

## The step

1. Use the shipped `opensnow-mcp` binary on a machine with a working OpenAI-compatible provider. The check uses a fresh temporary database and six synthetic tickets. It makes one one-token test request and five summary requests. A paid provider can charge for all six.
2. From the repository root, substitute the path to the shipped binary, the provider base URL and an installed model name in this command.

   ```sh
   python3 deploy/verify-ai-provider.py /path/to/opensnow-mcp http://localhost:11434/v1 MODEL
   ```

3. Enter the key at the hidden prompt or press Return for a local server without a key. The script saves a disabled connection, tests it, enables AI, runs the [five-row worksheet](help/turn-on-ai-functions.md) and reads the cost record back. It checks the sequence, model, five calls and matching reported token counts, then removes the connection and temporary database.
4. Paste the `PASS` line and binary version on #59 and close the follow-up. On failure, report the step and leave the check open. Keep keys, prompts and provider replies private.

## Why this needs Tom

The local build uses an in-process stand-in. Only someone with access to the chosen provider can verify the shipped binary against that server and authorize any account charges.
