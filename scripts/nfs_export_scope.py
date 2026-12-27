"""Narrow disposable NFSD exports to their one owned internal IPv4 lab subnet."""
import ipaddress
import json

ENV = 'FILE_MOVER_LAB_EXPORT_CLIENT'
PRIVATE = tuple(ipaddress.ip_network(v) for v in ('10.0.0.0/8', '172.16.0.0/12',
                                                '192.168.0.0/16'))


def validate(value):
    try:
        subnet = ipaddress.IPv4Network(value, strict=True)
    except (ValueError, TypeError) as error:
        raise ValueError('invalid lab export subnet') from error
    if (str(subnet) != value or not 16 <= subnet.prefixlen <= 30
            or not any(subnet.subnet_of(private) for private in PRIVATE)):
        raise ValueError('lab export subnet must be canonical RFC1918 /16 through /30')
    return value


def from_inventory(data, name):
    if (not isinstance(data, list) or len(data) != 1 or not isinstance(data[0], dict)
            or data[0].get('name') != name or data[0].get('internal') is not True):
        raise ValueError('one matching internal lab network required')
    subnets = data[0].get('subnets', [])
    # Current lab profiles are single-stack; refuse rather than guessing on a
    # changed network layout. No host interface/route or wildcard fallback.
    if len(subnets) != 1:
        raise ValueError('one IPv4 lab subnet required')
    return validate(subnets[0].get('subnet'))


def require_image(run, image):
    marker = run(['image', 'inspect', image, '--format',
                  '{{index .Config.Labels "file_mover.lab_export_scope"}}']).stdout.strip()
    if marker != 'subnet-v1':
        raise ValueError('rebuild the lab NFSD image: subnet-only export entrypoint required')


def environment(run, network, image):
    require_image(run, image)
    data = json.loads(run(['network', 'inspect', network]).stdout)
    return ['--env', ENV + '=' + from_inventory(data, network)]


def server_client(run, server):
    # Server creation supplied this checked value; check again before exportfs.
    value = run(['exec', server, 'printenv', ENV]).stdout.strip()
    return validate(value)
