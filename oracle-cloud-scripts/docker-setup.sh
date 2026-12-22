#!/usr/bin/env bash
set -euo pipefail
# Ubuntu 24.04 ARM64 on Oracle Cloud Ampere A1 (VM.Standard.A1.Flex, 2 OCPU / 12 GB)
# Run as the default ubuntu user after first SSH login.

sudo apt-get update
sudo apt-get -y upgrade
curl -fsSL https://get.docker.com | sudo sh
sudo usermod -aG docker ubuntu
sudo systemctl enable --now docker

# Verify (new login needed for group membership; use sudo for first check)
sudo docker --version
sudo docker compose version
sudo docker run --rm hello-world

# Notes:
# - Open ports in BOTH places if a service needs public access:
#   1) OCI Console > VCN > Security Lists > ingress rules (e.g. 80/443)
#   2) Host iptables on Oracle Ubuntu images (SSH only by default)
# - Keep A1 shape at <= 2 OCPU / 12 GB total and boot+block volumes <= 200 GB
#   to stay inside Always Free limits.
# - Set a budget alert in OCI Billing after account creation.
